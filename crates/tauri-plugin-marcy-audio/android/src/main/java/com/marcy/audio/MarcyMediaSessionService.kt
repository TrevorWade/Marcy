package com.marcy.audio

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes as PlatformAudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.DefaultAudioSink
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin

@OptIn(UnstableApi::class)
class MarcyMediaSessionService : MediaSessionService() {

    companion object {
        @Volatile
        var activeService: MarcyMediaSessionService? = null
            private set

        private const val PREFS_RESUME = "marcy_playback_resume"
        private const val KEY_URI = "uri"
        private const val KEY_TITLE = "title"
        private const val KEY_ARTIST = "artist"
        private const val KEY_ALBUM = "album"
        private const val KEY_POSITION_MS = "position_ms"
        private const val KEY_IS_AUDIOBOOK = "is_audiobook"
    }

    private val mediaAttrs = AudioAttributes.Builder()
        .setUsage(C.USAGE_MEDIA)
        .setContentType(C.AUDIO_CONTENT_TYPE_MUSIC)
        .build()

    private val eqA = MarcyEqAudioProcessor()
    private val eqB = MarcyEqAudioProcessor()

    private lateinit var audioManager: AudioManager
    private lateinit var playerA: ExoPlayer
    private lateinit var playerB: ExoPlayer
    private lateinit var activePlayer: ExoPlayer
    private lateinit var standbyPlayer: ExoPlayer

    private var fadingPlayer: ExoPlayer? = null
    private var mediaSession: MediaSession? = null
    private val mainHandler = Handler(Looper.getMainLooper())

    private var hasAudioFocus = false
    private var resumeOnFocusGain = false
    private var duckMultiplier = 1.0f
    private var focusRequest: AudioFocusRequest? = null
    private var focusForAudiobook: Boolean? = null
    private var lastResumePersistMs: Long = 0L

    private var masterVolume: Float = 1.0f
    private var currentSpeed: Float = 1.0f
    private var requestedCrossfadeMs: Int = 0
    private var currentIsAudiobook: Boolean = false
    private var stagedTrack: MarcyAudioBridge.StagedTrackInfo? = null
    private var standbyPreparedUri: String? = null
    private var standbyFailedUri: String? = null

    private var fadeStartMs: Long = 0L
    private var fadeTriggerMs: Long = 0L
    private var fadeDurationMs: Long = 0L
    private var fadeStartedAudio: Boolean = false
    private var lastPositionEmitMs: Long = 0L
    private var isDestroyed: Boolean = false

    private val focusChangeListener = AudioManager.OnAudioFocusChangeListener { focusChange ->
        mainHandler.post {
            if (isDestroyed) return@post
            when (focusChange) {
                AudioManager.AUDIOFOCUS_LOSS -> {
                    hasAudioFocus = false
                    resumeOnFocusGain = false
                    pauseAll()
                }

                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                    val shouldResume = resumeOnFocusGain || activePlayer.playWhenReady
                    hasAudioFocus = false
                    pauseAllInternal(clearResume = false)
                    resumeOnFocusGain = shouldResume
                }

                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> {
                    if (currentIsAudiobook) {
                        val shouldResume = resumeOnFocusGain || activePlayer.playWhenReady
                        hasAudioFocus = false
                        pauseAllInternal(clearResume = false)
                        resumeOnFocusGain = shouldResume
                    } else {
                        duckMultiplier = 0.25f
                        applyActiveVolumeIfNotFading()
                    }
                }

                AudioManager.AUDIOFOCUS_GAIN -> {
                    hasAudioFocus = true
                    duckMultiplier = 1.0f
                    applyActiveVolumeIfNotFading()
                    if (resumeOnFocusGain) {
                        resumeOnFocusGain = false
                        activePlayer.play()
                    }
                }
            }
        }
    }

    private val fadeTicker = object : Runnable {
        override fun run() {
            val outgoing = fadingPlayer ?: return
            val incoming = activePlayer
            val now = SystemClock.elapsedRealtime()

            // Wait briefly for incoming decoder to begin rendering before sweeping volume
            if (!fadeStartedAudio) {
                if (incoming.isPlaying || (now - fadeTriggerMs) >= 500L) {
                    fadeStartedAudio = true
                    fadeStartMs = now
                } else {
                    outgoing.volume = (masterVolume * duckMultiplier).coerceIn(0f, 1f)
                    incoming.volume = 0f
                    mainHandler.postDelayed(this, 25L)
                    return
                }
            }

            val elapsed = (now - fadeStartMs).coerceAtLeast(0L)
            val dur = fadeDurationMs.coerceAtLeast(1L)
            val t = (elapsed.toFloat() / dur.toFloat()).coerceIn(0f, 1f)
            val angle = t.toDouble() * (PI / 2.0)

            val effMaster = (masterVolume * duckMultiplier).coerceIn(0f, 1f)
            val outGain = cos(angle).toFloat() * effMaster
            val inGain = sin(angle).toFloat() * effMaster

            outgoing.volume = outGain.coerceIn(0f, 1f)
            incoming.volume = inGain.coerceIn(0f, 1f)

            if (t >= 1f || outgoing.playbackState == Player.STATE_ENDED || outgoing.playbackState == Player.STATE_IDLE) {
                finishFadeOut()
            } else {
                mainHandler.postDelayed(this, 30L)
            }
        }
    }

    private val positionTicker = object : Runnable {
        override fun run() {
            val p = activePlayer
            if (p.isPlaying) {
                val now = SystemClock.elapsedRealtime()
                val dur = if (p.duration == C.TIME_UNSET) 0L else p.duration.coerceAtLeast(0L)
                val pos = p.currentPosition.coerceAtLeast(0L)

                if (now - lastPositionEmitMs >= 380L) {
                    lastPositionEmitMs = now
                    MarcyAudioBridge.emitPosition(pos, dur)
                }
                if (now - lastResumePersistMs >= 5000L) {
                    lastResumePersistMs = now
                    persistResumePosition(pos)
                }

                maybePreprepareOrCrossfade(p, pos, dur)
                mainHandler.postDelayed(this, 150L)
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        audioManager = getSystemService(Context.AUDIO_SERVICE) as AudioManager

        eqA.updateConfig(MarcyAudioBridge.eqEnabled, MarcyAudioBridge.eqPreampDb, MarcyAudioBridge.eqBandsDb)
        eqB.updateConfig(MarcyAudioBridge.eqEnabled, MarcyAudioBridge.eqPreampDb, MarcyAudioBridge.eqBandsDb)
        masterVolume = MarcyAudioBridge.currentMasterVolume
        currentSpeed = MarcyAudioBridge.currentSpeed
        requestedCrossfadeMs = MarcyAudioBridge.currentCrossfadeMs
        stagedTrack = MarcyAudioBridge.currentStagedTrack

        // Both players disable per-player audio focus so dual-player crossfade never pauses
        // the outgoing player; MarcyMediaSessionService manages one shared AudioFocus lease.
        playerA = buildExoPlayer(eqA)
        playerB = buildExoPlayer(eqB)
        activePlayer = playerA
        standbyPlayer = playerB

        attachListener(playerA)
        attachListener(playerB)

        val forwardingPlayer = MarcyForwardingPlayer(activePlayer)
        val sessionBuilder = MediaSession.Builder(this, forwardingPlayer)
            .setCallback(object : MediaSession.Callback {
                override fun onPlaybackResumption(
                    mediaSession: MediaSession,
                    controller: MediaSession.ControllerInfo
                ): com.google.common.util.concurrent.ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
                    val item = activePlayer.currentMediaItem
                    if (item != null) {
                        return com.google.common.util.concurrent.Futures.immediateFuture(
                            MediaSession.MediaItemsWithStartPosition(
                                listOf(item),
                                0,
                                activePlayer.currentPosition.coerceAtLeast(0L)
                            )
                        )
                    }
                    val restored = loadResumeMediaItem()
                    return if (restored != null) {
                        val (mediaItem, posMs, isBook) = restored
                        currentIsAudiobook = isBook
                        com.google.common.util.concurrent.Futures.immediateFuture(
                            MediaSession.MediaItemsWithStartPosition(
                                listOf(mediaItem),
                                0,
                                posMs
                            )
                        )
                    } else {
                        com.google.common.util.concurrent.Futures.immediateFailedFuture(
                            UnsupportedOperationException("No active media item to resume")
                        )
                    }
                }
            })

        packageManager.getLaunchIntentForPackage(packageName)?.let { launchIntent ->
            launchIntent.flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            val pendingIntent = PendingIntent.getActivity(
                this,
                0,
                launchIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
            sessionBuilder.setSessionActivity(pendingIntent)
        }

        mediaSession = sessionBuilder.build()
        activeService = this
    }

    private fun buildExoPlayer(eq: MarcyEqAudioProcessor): ExoPlayer {
        val renderersFactory = object : DefaultRenderersFactory(this) {
            override fun buildAudioSink(
                context: Context,
                enableFloatOutput: Boolean,
                enableAudioTrackPlaybackParams: Boolean
            ): AudioSink {
                return DefaultAudioSink.Builder(context)
                    .setEnableFloatOutput(enableFloatOutput)
                    .setEnableAudioTrackPlaybackParams(enableAudioTrackPlaybackParams)
                    .setAudioProcessors(arrayOf(eq))
                    .build()
            }
        }
        return ExoPlayer.Builder(this, renderersFactory)
            .setAudioAttributes(mediaAttrs, false)
            .setHandleAudioBecomingNoisy(true)
            .setWakeMode(androidx.media3.common.C.WAKE_MODE_LOCAL)
            .build()
            .apply {
                volume = masterVolume
                setPlaybackParameters(PlaybackParameters(currentSpeed, 1.0f))
            }
    }

    private fun requestAudioFocusIfNeeded(): Int {
        val wantAudiobook = currentIsAudiobook
        if (hasAudioFocus && focusForAudiobook == wantAudiobook) {
            return AudioManager.AUDIOFOCUS_REQUEST_GRANTED
        }
        val result = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            focusRequest?.let {
                audioManager.abandonAudioFocusRequest(it)
                focusRequest = null
            }
            val contentType = if (wantAudiobook) {
                PlatformAudioAttributes.CONTENT_TYPE_SPEECH
            } else {
                PlatformAudioAttributes.CONTENT_TYPE_MUSIC
            }
            val attrs = PlatformAudioAttributes.Builder()
                .setUsage(PlatformAudioAttributes.USAGE_MEDIA)
                .setContentType(contentType)
                .build()
            val req = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(attrs)
                .setWillPauseWhenDucked(wantAudiobook)
                .setAcceptsDelayedFocusGain(true)
                .setOnAudioFocusChangeListener(focusChangeListener)
                .build()
            focusRequest = req
            focusForAudiobook = wantAudiobook
            audioManager.requestAudioFocus(req)
        } else {
            focusForAudiobook = wantAudiobook
            @Suppress("DEPRECATION")
            audioManager.requestAudioFocus(
                focusChangeListener,
                AudioManager.STREAM_MUSIC,
                AudioManager.AUDIOFOCUS_GAIN
            )
        }
        when (result) {
            AudioManager.AUDIOFOCUS_REQUEST_GRANTED -> {
                hasAudioFocus = true
                duckMultiplier = 1.0f
                resumeOnFocusGain = false
                applyActiveVolumeIfNotFading()
            }

            AudioManager.AUDIOFOCUS_REQUEST_DELAYED -> {
                hasAudioFocus = false
                resumeOnFocusGain = true
            }

            else -> {
                hasAudioFocus = false
                resumeOnFocusGain = false
            }
        }
        return result
    }

    private fun abandonAudioFocusIfHeld() {
        if (!hasAudioFocus && focusRequest == null) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            focusRequest?.let { audioManager.abandonAudioFocusRequest(it) }
            focusRequest = null
        } else if (hasAudioFocus) {
            @Suppress("DEPRECATION")
            audioManager.abandonAudioFocus(focusChangeListener)
        }
        hasAudioFocus = false
        focusForAudiobook = null
    }

    private fun persistResumeTrack(item: MediaItem, positionMs: Long, isAudiobook: Boolean) {
        val uri = item.localConfiguration?.uri?.toString() ?: return
        val meta = item.mediaMetadata
        getSharedPreferences(PREFS_RESUME, Context.MODE_PRIVATE).edit()
            .putString(KEY_URI, uri)
            .putString(KEY_TITLE, meta.title?.toString() ?: "")
            .putString(KEY_ARTIST, meta.artist?.toString() ?: "")
            .putString(KEY_ALBUM, meta.albumTitle?.toString() ?: "")
            .putLong(KEY_POSITION_MS, positionMs.coerceAtLeast(0L))
            .putBoolean(KEY_IS_AUDIOBOOK, isAudiobook)
            .apply()
    }

    private fun persistResumePosition(positionMs: Long) {
        val item = activePlayer.currentMediaItem ?: return
        persistResumeTrack(item, positionMs, currentIsAudiobook)
    }

    private fun loadResumeMediaItem(): Triple<MediaItem, Long, Boolean>? {
        val prefs = getSharedPreferences(PREFS_RESUME, Context.MODE_PRIVATE)
        val uriStr = prefs.getString(KEY_URI, null)?.takeIf { it.isNotBlank() } ?: return null
        val title = prefs.getString(KEY_TITLE, "") ?: ""
        val artist = prefs.getString(KEY_ARTIST, "") ?: ""
        val album = prefs.getString(KEY_ALBUM, "") ?: ""
        val posMs = prefs.getLong(KEY_POSITION_MS, 0L).coerceAtLeast(0L)
        val isBook = prefs.getBoolean(KEY_IS_AUDIOBOOK, false)
        val parsedUri = if (uriStr.startsWith("content://") || uriStr.startsWith("file://") || uriStr.startsWith("http")) {
            android.net.Uri.parse(uriStr)
        } else {
            android.net.Uri.fromFile(java.io.File(uriStr))
        }
        val meta = androidx.media3.common.MediaMetadata.Builder()
            .setTitle(title.ifBlank { "Unknown Title" })
            .setArtist(artist.ifBlank { "Unknown Artist" })
            .setAlbumTitle(album.ifBlank { "Unknown Album" })
            .build()
        val item = MediaItem.Builder()
            .setUri(parsedUri)
            .setMediaMetadata(meta)
            .build()
        return Triple(item, posMs, isBook)
    }

    private fun applyActiveVolumeIfNotFading() {
        if (fadingPlayer == null) {
            activePlayer.volume = (masterVolume * duckMultiplier).coerceIn(0f, 1f)
        }
    }

    private fun attachListener(exo: ExoPlayer) {
        exo.addListener(object : Player.Listener {
            override fun onIsPlayingChanged(isPlaying: Boolean) {
                if (exo !== activePlayer) return
                emitCurrentState(exo)
                mainHandler.removeCallbacks(positionTicker)
                if (isPlaying) {
                    lastPositionEmitMs = 0L
                    mainHandler.post(positionTicker)
                }
            }

            override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
                if (exo !== activePlayer) return
                if (!playWhenReady && reason == Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_BECOMING_NOISY) {
                    resumeOnFocusGain = false
                    cancelCrossfade()
                    abandonAudioFocusIfHeld()
                    persistResumePosition(exo.currentPosition)
                    emitCurrentState(exo)
                }
            }

            override fun onPlaybackStateChanged(playbackState: Int) {
                if (exo !== activePlayer) return
                emitCurrentState(exo)
                if (playbackState == Player.STATE_ENDED) {
                    mainHandler.removeCallbacks(positionTicker)
                    resumeOnFocusGain = false
                    abandonAudioFocusIfHeld()
                    MarcyAudioBridge.emitCompleted()
                }
            }

            override fun onPlayerError(error: PlaybackException) {
                if (exo === standbyPlayer && exo !== fadingPlayer) {
                    val failedUri = standbyPreparedUri
                    if (failedUri != null) {
                        standbyFailedUri = failedUri
                    }
                    resetStandby()
                    MarcyAudioBridge.emitError(
                        "Pre-load failed for next track: ${error.message ?: error.errorCodeName}"
                    )
                    return
                }
                if (exo !== activePlayer) return
                cancelCrossfade()
                MarcyAudioBridge.emitError(error.message ?: "ExoPlayer error (${error.errorCodeName})")
            }
        })
    }

    fun loadTrackAndPlay(item: MediaItem, isAudiobook: Boolean, startPosMs: Long) {
        cancelCrossfade()
        resetStandby()
        stagedTrack = null
        MarcyAudioBridge.clearStagedTrack()
        standbyFailedUri = null
        currentIsAudiobook = isAudiobook

        persistResumeTrack(item, startPosMs, isAudiobook)
        lastResumePersistMs = SystemClock.elapsedRealtime()

        activePlayer.setPlaybackParameters(PlaybackParameters(currentSpeed, 1.0f))
        activePlayer.volume = (masterVolume * duckMultiplier).coerceIn(0f, 1f)
        activePlayer.setMediaItem(item, startPosMs.coerceAtLeast(0L))
        activePlayer.prepare()
        if (requestAudioFocusIfNeeded() == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            activePlayer.play()
        } else {
            activePlayer.pause()
            emitCurrentState(activePlayer)
        }
    }

    fun setStagedNext(staged: MarcyAudioBridge.StagedTrackInfo?) {
        stagedTrack = staged
        standbyFailedUri = null
        if (staged == null || (standbyPreparedUri != null && standbyPreparedUri != staged.uri)) {
            if (fadingPlayer == null) {
                resetStandby()
            }
        }
    }

    fun playActive() {
        if (requestAudioFocusIfNeeded() == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            activePlayer.play()
        } else {
            emitCurrentState(activePlayer)
        }
    }

    fun pauseAll() {
        pauseAllInternal(clearResume = true)
    }

    private fun pauseAllInternal(clearResume: Boolean) {
        if (clearResume) {
            resumeOnFocusGain = false
        }
        cancelCrossfade()
        activePlayer.pause()
        persistResumePosition(activePlayer.currentPosition)
        if (clearResume) {
            abandonAudioFocusIfHeld()
        }
    }

    fun seekActive(positionMs: Long) {
        cancelCrossfade()
        activePlayer.seekTo(positionMs.coerceAtLeast(0L))
    }

    fun setMasterVolume(volume: Float) {
        masterVolume = if (volume.isFinite()) volume.coerceIn(0f, 1f) else 1f
        applyActiveVolumeIfNotFading()
    }

    fun setPlaybackSpeed(speed: Float) {
        currentSpeed = if (speed.isFinite()) speed.coerceIn(0.5f, 3.0f) else 1.0f
        activePlayer.setPlaybackParameters(PlaybackParameters(currentSpeed, 1.0f))
        if (fadingPlayer == null) {
            standbyPlayer.setPlaybackParameters(PlaybackParameters(currentSpeed, 1.0f))
        }
    }

    fun setCrossfadeMs(durationMs: Int) {
        requestedCrossfadeMs = durationMs.coerceIn(0, 12000)
    }

    fun setEqConfig(enabled: Boolean, preampDb: Float, bandsDb: FloatArray) {
        eqA.updateConfig(enabled, preampDb, bandsDb)
        eqB.updateConfig(enabled, preampDb, bandsDb)
    }

    private fun computeEffectiveCrossfadeMs(durationMs: Long, next: MarcyAudioBridge.StagedTrackInfo?): Int {
        if (next == null || currentIsAudiobook || next.isAudiobook || requestedCrossfadeMs < 200 || durationMs <= 1000L) {
            return 0
        }
        val maxCur = durationMs / 2L
        val maxNext = if (next.durationMs > 1000L) next.durationMs / 2L else 12000L
        val eff = minOf(requestedCrossfadeMs.toLong(), maxCur, maxNext).toInt()
        return if (eff >= 200) eff else 0
    }

    private fun maybePreprepareOrCrossfade(cur: ExoPlayer, posMs: Long, durMs: Long) {
        if (fadingPlayer != null) return
        val next = stagedTrack ?: return
        if (standbyFailedUri != null && standbyFailedUri == next.uri) return
        val effCfMs = computeEffectiveCrossfadeMs(durMs, next)
        if (effCfMs < 200) return

        val remaining = (durMs - posMs).coerceAtLeast(0L)
        if (remaining <= effCfMs.toLong() + 2500L && standbyPreparedUri != next.uri) {
            standbyPlayer.stop()
            standbyPlayer.clearMediaItems()
            standbyPlayer.setPlaybackParameters(PlaybackParameters(currentSpeed, 1.0f))
            standbyPlayer.volume = 0f
            standbyPlayer.setMediaItem(next.mediaItem, 0L)
            standbyPlayer.prepare()
            standbyPreparedUri = next.uri
        }

        if (remaining <= effCfMs.toLong()) {
            triggerCrossfade(cur, standbyPlayer, next, effCfMs)
        }
    }

    private fun triggerCrossfade(
        outgoing: ExoPlayer,
        incoming: ExoPlayer,
        next: MarcyAudioBridge.StagedTrackInfo,
        effCfMs: Int
    ) {
        if (standbyPreparedUri != next.uri) {
            incoming.stop()
            incoming.clearMediaItems()
            incoming.setMediaItem(next.mediaItem, 0L)
            incoming.prepare()
        }

        incoming.setPlaybackParameters(PlaybackParameters(currentSpeed, 1.0f))
        incoming.volume = 0f

        activePlayer = incoming
        standbyPlayer = outgoing
        fadingPlayer = outgoing
        currentIsAudiobook = next.isAudiobook
        stagedTrack = null
        MarcyAudioBridge.clearStagedTrack()
        standbyPreparedUri = null
        standbyFailedUri = null

        mediaSession?.setPlayer(MarcyForwardingPlayer(incoming))
        persistResumeTrack(next.mediaItem, 0L, next.isAudiobook)
        lastResumePersistMs = SystemClock.elapsedRealtime()
        incoming.play()

        val now = SystemClock.elapsedRealtime()
        fadeTriggerMs = now
        fadeStartMs = now
        fadeDurationMs = effCfMs.toLong()
        fadeStartedAudio = incoming.isPlaying
        mainHandler.removeCallbacks(fadeTicker)
        mainHandler.post(fadeTicker)

        MarcyAudioBridge.emitTransitioned(next.uri, 0L, next.durationMs.coerceAtLeast(0L))
    }

    private fun finishFadeOut() {
        mainHandler.removeCallbacks(fadeTicker)
        fadingPlayer?.let { outgoing ->
            outgoing.stop()
            outgoing.clearMediaItems()
            outgoing.volume = (masterVolume * duckMultiplier).coerceIn(0f, 1f)
        }
        fadingPlayer = null
        activePlayer.volume = (masterVolume * duckMultiplier).coerceIn(0f, 1f)
    }

    private fun cancelCrossfade() {
        if (fadingPlayer != null) {
            finishFadeOut()
        } else {
            mainHandler.removeCallbacks(fadeTicker)
            applyActiveVolumeIfNotFading()
        }
    }

    private fun resetStandby() {
        if (fadingPlayer === standbyPlayer) return
        standbyPlayer.stop()
        standbyPlayer.clearMediaItems()
        standbyPreparedUri = null
    }

    private fun emitCurrentState(p: ExoPlayer) {
        val dur = if (p.duration == C.TIME_UNSET) 0L else p.duration.coerceAtLeast(0L)
        val pos = p.currentPosition.coerceAtLeast(0L)
        val status = when {
            p.isPlaying -> "playing"
            p.playbackState == Player.STATE_BUFFERING -> "buffering"
            p.playbackState == Player.STATE_IDLE || p.playbackState == Player.STATE_ENDED -> "stopped"
            else -> "paused"
        }
        MarcyAudioBridge.emitState(status, pos, dur)
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession? {
        return mediaSession
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        val p = activePlayer
        if (!p.playWhenReady || p.playbackState == Player.STATE_IDLE || p.playbackState == Player.STATE_ENDED) {
            stopSelf()
        }
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        isDestroyed = true
        resumeOnFocusGain = false
        if (activePlayer.playbackState != Player.STATE_IDLE) {
            persistResumePosition(activePlayer.currentPosition)
        }
        if (activeService === this) {
            activeService = null
        }
        mainHandler.removeCallbacksAndMessages(null)
        abandonAudioFocusIfHeld()
        mediaSession?.run {
            release()
            mediaSession = null
        }
        playerA.release()
        playerB.release()
        super.onDestroy()
    }

    private inner class MarcyForwardingPlayer(wrapped: Player) : ForwardingPlayer(wrapped) {
        override fun getAvailableCommands(): Player.Commands {
            return super.getAvailableCommands().buildUpon()
                .add(COMMAND_SEEK_TO_NEXT)
                .add(COMMAND_SEEK_TO_NEXT_MEDIA_ITEM)
                .add(COMMAND_SEEK_TO_PREVIOUS)
                .add(COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM)
                .build()
        }

        override fun isCommandAvailable(command: Int): Boolean {
            return when (command) {
                COMMAND_SEEK_TO_NEXT,
                COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
                COMMAND_SEEK_TO_PREVIOUS,
                COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM -> true
                else -> super.isCommandAvailable(command)
            }
        }

        override fun play() {
            if (requestAudioFocusIfNeeded() == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                super.play()
            } else {
                emitCurrentState(activePlayer)
            }
        }

        override fun pause() {
            resumeOnFocusGain = false
            cancelCrossfade()
            super.pause()
            persistResumePosition(activePlayer.currentPosition)
            abandonAudioFocusIfHeld()
        }

        override fun seekTo(positionMs: Long) {
            cancelCrossfade()
            super.seekTo(positionMs)
        }

        override fun seekTo(mediaItemIndex: Int, positionMs: Long) {
            cancelCrossfade()
            super.seekTo(mediaItemIndex, positionMs)
        }

        override fun seekToNext() {
            MarcyAudioBridge.emitRemoteCommand("next")
        }

        override fun seekToNextMediaItem() {
            MarcyAudioBridge.emitRemoteCommand("next")
        }

        override fun seekToPrevious() {
            MarcyAudioBridge.emitRemoteCommand("previous")
        }

        override fun seekToPreviousMediaItem() {
            MarcyAudioBridge.emitRemoteCommand("previous")
        }
    }
}
