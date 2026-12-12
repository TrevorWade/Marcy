package com.marcy.audio

import android.app.PendingIntent
import android.content.Intent
import android.os.Handler
import android.os.Looper
import androidx.annotation.OptIn
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService

@OptIn(UnstableApi::class)
class MarcyMediaSessionService : MediaSessionService() {
    private var player: ExoPlayer? = null
    private var mediaSession: MediaSession? = null
    private val mainHandler = Handler(Looper.getMainLooper())

    private val positionTicker = object : Runnable {
        override fun run() {
            val p = player
            if (p != null && p.isPlaying) {
                val dur = if (p.duration == C.TIME_UNSET) 0L else p.duration.coerceAtLeast(0L)
                MarcyAudioBridge.emitPosition(p.currentPosition.coerceAtLeast(0L), dur)
                mainHandler.postDelayed(this, 500L)
            }
        }
    }

    override fun onCreate() {
        super.onCreate()

        val audioAttributes = AudioAttributes.Builder()
            .setUsage(C.USAGE_MEDIA)
            .setContentType(C.AUDIO_CONTENT_TYPE_MUSIC)
            .build()

        val exoPlayer = ExoPlayer.Builder(this)
            .setAudioAttributes(audioAttributes, true)
            .setHandleAudioBecomingNoisy(true)
            .build()

        exoPlayer.addListener(object : Player.Listener {
            override fun onIsPlayingChanged(isPlaying: Boolean) {
                emitCurrentState(exoPlayer)
                mainHandler.removeCallbacks(positionTicker)
                if (isPlaying) {
                    mainHandler.post(positionTicker)
                }
            }

            override fun onPlaybackStateChanged(playbackState: Int) {
                emitCurrentState(exoPlayer)
                if (playbackState == Player.STATE_ENDED) {
                    mainHandler.removeCallbacks(positionTicker)
                    MarcyAudioBridge.emitCompleted()
                }
            }

            override fun onPlayerError(error: PlaybackException) {
                MarcyAudioBridge.emitError(error.message ?: "ExoPlayer error (${error.errorCodeName})")
            }
        })

        player = exoPlayer

        val forwardingPlayer = MarcyForwardingPlayer(exoPlayer)
        val sessionBuilder = MediaSession.Builder(this, forwardingPlayer)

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
        val p = player
        if (p == null || !p.playWhenReady || p.playbackState == Player.STATE_IDLE || p.playbackState == Player.STATE_ENDED) {
            stopSelf()
        }
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        mainHandler.removeCallbacks(positionTicker)
        mediaSession?.run {
            player.release()
            release()
            mediaSession = null
        }
        player = null
        super.onDestroy()
    }

    private class MarcyForwardingPlayer(wrapped: Player) : ForwardingPlayer(wrapped) {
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
