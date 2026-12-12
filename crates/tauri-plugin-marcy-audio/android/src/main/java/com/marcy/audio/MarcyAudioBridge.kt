package com.marcy.audio

import android.content.ComponentName
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Handler
import android.os.Looper
import androidx.core.content.ContextCompat
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackParameters
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import app.tauri.plugin.JSObject
import com.google.common.util.concurrent.ListenableFuture
import java.io.ByteArrayOutputStream
import java.util.concurrent.Executors
import kotlin.math.max
import kotlin.math.roundToInt

object MarcyAudioBridge {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val ioExecutor = Executors.newSingleThreadExecutor()

    private var controllerFuture: ListenableFuture<MediaController>? = null
    private var controller: MediaController? = null
    private val pendingActions = mutableListOf<(MediaController) -> Unit>()

    @Volatile
    private var eventSink: ((JSObject) -> Unit)? = null

    @Volatile
    private var stagedNextUri: String? = null

    @Volatile
    private var crossfadeDurationMs: Int = 0

    fun setEventSink(sink: (JSObject) -> Unit) {
        eventSink = sink
    }

    private fun withController(context: Context, action: (MediaController) -> Unit) {
        val appContext = context.applicationContext
        mainHandler.post {
            val current = controller
            if (current != null && current.isConnected) {
                action(current)
                return@post
            }

            pendingActions.add(action)
            if (controllerFuture == null) {
                val token = SessionToken(
                    appContext,
                    ComponentName(appContext, MarcyMediaSessionService::class.java)
                )
                val future = MediaController.Builder(appContext, token).buildAsync()
                controllerFuture = future
                future.addListener({
                    try {
                        val mc = future.get()
                        controller = mc
                        val queued = pendingActions.toList()
                        pendingActions.clear()
                        queued.forEach { it(mc) }
                    } catch (e: Exception) {
                        controllerFuture = null
                        pendingActions.clear()
                        emitError("Failed to connect MediaController: ${e.message}")
                    }
                }, ContextCompat.getMainExecutor(appContext))
            }
        }
    }

    fun loadAndPlay(
        context: Context,
        uri: String,
        title: String,
        artist: String,
        album: String,
        startPosMs: Long
    ) {
        val appContext = context.applicationContext
        ioExecutor.execute {
            val artworkBytes = extractScaledArtwork(appContext, uri)
            withController(appContext) { mc ->
                val metaBuilder = MediaMetadata.Builder()
                    .setTitle(title.ifBlank { "Unknown Title" })
                    .setArtist(artist.ifBlank { "Unknown Artist" })
                    .setAlbumTitle(album.ifBlank { "Unknown Album" })

                if (artworkBytes != null) {
                    metaBuilder.setArtworkData(artworkBytes, MediaMetadata.PICTURE_TYPE_FRONT_COVER)
                }

                val parsedUri = if (uri.startsWith("content://") || uri.startsWith("file://") || uri.startsWith("http")) {
                    Uri.parse(uri)
                } else {
                    Uri.fromFile(java.io.File(uri))
                }

                val item = MediaItem.Builder()
                    .setUri(parsedUri)
                    .setMediaMetadata(metaBuilder.build())
                    .build()

                mc.setMediaItem(item, startPosMs.coerceAtLeast(0L))
                mc.prepare()
                mc.play()
            }
        }
    }

    fun stageNext(uri: String?) {
        stagedNextUri = uri
    }

    fun play(context: Context) {
        withController(context) { it.play() }
    }

    fun pause(context: Context) {
        withController(context) { it.pause() }
    }

    fun seekTo(context: Context, positionMs: Long) {
        withController(context) { it.seekTo(positionMs.coerceAtLeast(0L)) }
    }

    fun setVolume(context: Context, volume: Float) {
        withController(context) { it.volume = volume.coerceIn(0f, 1f) }
    }

    fun setSpeed(context: Context, speed: Float) {
        val clamped = speed.coerceIn(0.5f, 3.0f)
        withController(context) { it.setPlaybackParameters(PlaybackParameters(clamped, 1.0f)) }
    }

    fun setCrossfadeMs(durationMs: Int) {
        crossfadeDurationMs = durationMs.coerceIn(0, 12000)
    }

    private fun extractScaledArtwork(context: Context, uriString: String): ByteArray? {
        val retriever = MediaMetadataRetriever()
        return try {
            if (uriString.startsWith("content://") || uriString.startsWith("file://")) {
                retriever.setDataSource(context, Uri.parse(uriString))
            } else {
                retriever.setDataSource(uriString)
            }
            val raw = retriever.embeddedPicture ?: return null
            val decoded = BitmapFactory.decodeByteArray(raw, 0, raw.size) ?: return null
            val maxDim = 512
            val w = decoded.width
            val h = decoded.height
            val scaled = if (w > maxDim || h > maxDim) {
                val scale = maxDim.toFloat() / max(w, h).toFloat()
                val nw = (w * scale).roundToInt().coerceAtLeast(1)
                val nh = (h * scale).roundToInt().coerceAtLeast(1)
                Bitmap.createScaledBitmap(decoded, nw, nh, true).also {
                    if (it !== decoded) decoded.recycle()
                }
            } else {
                decoded
            }
            val out = ByteArrayOutputStream()
            scaled.compress(Bitmap.CompressFormat.JPEG, 85, out)
            scaled.recycle()
            out.toByteArray()
        } catch (_: Exception) {
            null
        } finally {
            try {
                retriever.release()
            } catch (_: Exception) {
            }
        }
    }

    fun emitState(status: String, positionMs: Long, durationMs: Long) {
        val payload = JSObject().apply {
            put("kind", "state")
            put("status", status)
            put("positionMs", positionMs)
            put("durationMs", durationMs)
        }
        eventSink?.invoke(payload)
    }

    fun emitPosition(positionMs: Long, durationMs: Long) {
        val payload = JSObject().apply {
            put("kind", "position")
            put("positionMs", positionMs)
            put("durationMs", durationMs)
        }
        eventSink?.invoke(payload)
    }

    fun emitCompleted() {
        val payload = JSObject().apply {
            put("kind", "completed")
        }
        eventSink?.invoke(payload)
    }

    fun emitRemoteCommand(command: String, seekMs: Long? = null) {
        val payload = JSObject().apply {
            put("kind", "remote")
            put("command", command)
            if (seekMs != null) {
                put("seekMs", seekMs)
            }
        }
        eventSink?.invoke(payload)
    }

    fun emitError(message: String) {
        val payload = JSObject().apply {
            put("kind", "error")
            put("message", message)
        }
        eventSink?.invoke(payload)
    }
}
