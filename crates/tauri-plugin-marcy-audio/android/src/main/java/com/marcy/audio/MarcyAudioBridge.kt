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
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.max
import kotlin.math.roundToInt

object MarcyAudioBridge {
    data class StagedTrackInfo(
        val uri: String,
        val mediaItem: MediaItem,
        val durationMs: Long,
        val isAudiobook: Boolean
    )

    private val mainHandler = Handler(Looper.getMainLooper())
    private val ioExecutor = Executors.newSingleThreadExecutor()
    private val loadSeq = AtomicLong(0L)
    private val stageSeq = AtomicLong(0L)
    private val stageLock = Any()

    private var controllerFuture: ListenableFuture<MediaController>? = null
    private var controller: MediaController? = null
    private val pendingActions = mutableListOf<(MediaController) -> Unit>()

    @Volatile
    private var eventSink: ((JSObject) -> Unit)? = null

    @Volatile
    var currentStagedTrack: StagedTrackInfo? = null
        private set

    @Volatile
    var currentMasterVolume: Float = 1.0f
        private set

    @Volatile
    var currentSpeed: Float = 1.0f
        private set

    @Volatile
    var currentCrossfadeMs: Int = 0
        private set

    @Volatile
    var eqEnabled: Boolean = false
        private set

    @Volatile
    var eqPreampDb: Float = 0f
        private set

    @Volatile
    var eqBandsDb: FloatArray = FloatArray(10)
        private set

    fun setEventSink(sink: (JSObject) -> Unit) {
        eventSink = sink
    }

    private const val MAX_ARTWORK_RAW_BYTES = 20 * 1024 * 1024

    private fun finiteCoerce(v: Float, min: Float, max: Float, fallback: Float): Float {
        return if (v.isFinite()) v.coerceIn(min, max) else fallback
    }

    fun clearStagedTrack() {
        synchronized(stageLock) {
            stageSeq.incrementAndGet()
            currentStagedTrack = null
        }
    }

    private fun resetController() {
        val fut = controllerFuture
        controller = null
        controllerFuture = null
        if (fut != null) {
            MediaController.releaseFuture(fut)
        }
    }

    private fun withController(context: Context, action: (MediaController) -> Unit) {
        val appContext = context.applicationContext
        mainHandler.post {
            val current = controller
            if (current != null) {
                if (current.isConnected) {
                    action(current)
                    return@post
                }
                resetController()
            }

            pendingActions.add(action)
            if (controllerFuture == null) {
                try {
                    val token = SessionToken(
                        appContext,
                        ComponentName(appContext, MarcyMediaSessionService::class.java)
                    )
                    val future = MediaController.Builder(appContext, token)
                        .setListener(object : MediaController.Listener {
                            override fun onDisconnected(mc: MediaController) {
                                mainHandler.post {
                                    if (controller === mc) {
                                        resetController()
                                    }
                                }
                            }
                        })
                        .buildAsync()
                    controllerFuture = future
                    future.addListener({
                        if (controllerFuture !== future) {
                            MediaController.releaseFuture(future)
                            return@addListener
                        }
                        try {
                            val mc = future.get()
                            if (!mc.isConnected) {
                                resetController()
                                pendingActions.clear()
                                emitError("MediaController disconnected during startup")
                                return@addListener
                            }
                            controller = mc
                            val queued = pendingActions.toList()
                            pendingActions.clear()
                            queued.forEach { queuedAction ->
                                try {
                                    queuedAction(mc)
                                } catch (e: Exception) {
                                    emitError("MediaController action failed: ${e.message}")
                                }
                            }
                        } catch (e: Exception) {
                            resetController()
                            pendingActions.clear()
                            emitError("Failed to connect MediaController: ${e.message}")
                        }
                    }, ContextCompat.getMainExecutor(appContext))
                } catch (e: Exception) {
                    resetController()
                    pendingActions.clear()
                    emitError("Failed to start MediaController: ${e.message}")
                }
            }
        }
    }

    private fun buildMediaItem(
        context: Context,
        uri: String,
        title: String,
        artist: String,
        album: String
    ): MediaItem {
        val artworkBytes = extractScaledArtwork(context, uri)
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

        return MediaItem.Builder()
            .setUri(parsedUri)
            .setMediaMetadata(metaBuilder.build())
            .build()
    }

    fun loadAndPlay(
        context: Context,
        uri: String,
        title: String,
        artist: String,
        album: String,
        mediaType: String,
        startPosMs: Long
    ) {
        val appContext = context.applicationContext
        val seq = loadSeq.incrementAndGet()
        val isAudiobook = mediaType.equals("audiobook", ignoreCase = true)

        ioExecutor.execute {
            if (seq != loadSeq.get()) return@execute
            val item = buildMediaItem(appContext, uri, title, artist, album)
            if (seq != loadSeq.get()) return@execute

            withController(appContext) { mc ->
                if (seq != loadSeq.get()) return@withController
                val service = MarcyMediaSessionService.activeService
                if (service != null) {
                    service.loadTrackAndPlay(item, isAudiobook, startPosMs)
                } else {
                    mc.setMediaItem(item, startPosMs.coerceAtLeast(0L))
                    mc.prepare()
                    mc.play()
                }
            }
        }
    }

    fun stageNext(
        context: Context,
        uri: String?,
        title: String = "",
        artist: String = "",
        album: String = "",
        durationMs: Long = 0L,
        mediaType: String = "music"
    ) {
        val seq = synchronized(stageLock) { stageSeq.incrementAndGet() }
        if (uri.isNullOrBlank()) {
            synchronized(stageLock) {
                if (seq == stageSeq.get()) {
                    currentStagedTrack = null
                }
            }
            mainHandler.post {
                if (seq == stageSeq.get()) {
                    MarcyMediaSessionService.activeService?.setStagedNext(null)
                }
            }
            return
        }

        val appContext = context.applicationContext
        val isAudiobook = mediaType.equals("audiobook", ignoreCase = true)
        ioExecutor.execute {
            if (seq != stageSeq.get()) return@execute
            val item = buildMediaItem(appContext, uri, title, artist, album)
            val staged = StagedTrackInfo(
                uri = uri,
                mediaItem = item,
                durationMs = durationMs.coerceAtLeast(0L),
                isAudiobook = isAudiobook
            )
            val accepted = synchronized(stageLock) {
                if (seq == stageSeq.get()) {
                    currentStagedTrack = staged
                    true
                } else {
                    false
                }
            }
            if (!accepted) return@execute
            mainHandler.post {
                if (seq == stageSeq.get()) {
                    MarcyMediaSessionService.activeService?.setStagedNext(staged)
                }
            }
        }
    }

    fun play(context: Context) {
        withController(context) { mc ->
            val service = MarcyMediaSessionService.activeService
            if (service != null) {
                service.playActive()
            } else {
                mc.play()
            }
        }
    }

    fun pause(context: Context) {
        withController(context) { mc ->
            val service = MarcyMediaSessionService.activeService
            if (service != null) {
                service.pauseAll()
            } else {
                mc.pause()
            }
        }
    }

    fun seekTo(context: Context, positionMs: Long) {
        withController(context) { mc ->
            val service = MarcyMediaSessionService.activeService
            if (service != null) {
                service.seekActive(positionMs)
            } else {
                mc.seekTo(positionMs.coerceAtLeast(0L))
            }
        }
    }

    fun setVolume(volume: Float) {
        val clamped = finiteCoerce(volume, 0f, 1f, 1f)
        currentMasterVolume = clamped
        mainHandler.post {
            MarcyMediaSessionService.activeService?.setMasterVolume(clamped)
                ?: controller?.let { it.volume = clamped }
        }
    }

    fun setSpeed(speed: Float) {
        val clamped = finiteCoerce(speed, 0.5f, 3.0f, 1.0f)
        currentSpeed = clamped
        mainHandler.post {
            MarcyMediaSessionService.activeService?.setPlaybackSpeed(clamped)
                ?: controller?.setPlaybackParameters(PlaybackParameters(clamped, 1.0f))
        }
    }

    fun setCrossfadeMs(durationMs: Int) {
        val clamped = durationMs.coerceIn(0, 12000)
        currentCrossfadeMs = clamped
        mainHandler.post {
            MarcyMediaSessionService.activeService?.setCrossfadeMs(clamped)
        }
    }

    fun setEq(enabled: Boolean, preampDb: Float, bandsDb: FloatArray) {
        val normalized = FloatArray(10) { i ->
            if (i < bandsDb.size) finiteCoerce(bandsDb[i], -12f, 12f, 0f) else 0f
        }
        val clampedPreamp = finiteCoerce(preampDb, -12f, 12f, 0f)
        eqEnabled = enabled
        eqPreampDb = clampedPreamp
        eqBandsDb = normalized
        MarcyMediaSessionService.activeService?.setEqConfig(enabled, clampedPreamp, normalized)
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
            if (raw.isEmpty() || raw.size > MAX_ARTWORK_RAW_BYTES) return null

            val maxDim = 512
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(raw, 0, raw.size, bounds)
            if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null

            var sampleSize = 1
            while ((bounds.outWidth / sampleSize) > maxDim * 2 || (bounds.outHeight / sampleSize) > maxDim * 2) {
                sampleSize *= 2
            }
            val decodeOpts = BitmapFactory.Options().apply {
                inSampleSize = sampleSize
                inPreferredConfig = Bitmap.Config.RGB_565
            }
            val decoded = BitmapFactory.decodeByteArray(raw, 0, raw.size, decodeOpts) ?: return null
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
        } catch (_: OutOfMemoryError) {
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

    fun emitTransitioned(uri: String, positionMs: Long, durationMs: Long) {
        val payload = JSObject().apply {
            put("kind", "transitioned")
            put("uri", uri)
            put("positionMs", positionMs)
            put("durationMs", durationMs)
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
