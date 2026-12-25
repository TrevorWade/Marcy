package com.marcy.audio

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.audio.AudioProcessor
import androidx.media3.common.audio.BaseAudioProcessor
import androidx.media3.common.util.UnstableApi
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.pow
import kotlin.math.sin
import kotlin.math.sqrt
import kotlin.math.tanh

/**
 * 10-band RBJ Biquad Graphic EQ + Preamp + Soft Limiter AudioProcessor for Media3 ExoPlayer.
 * Band centers match the Rust desktop engine: 31Hz..16kHz (-12dB..+12dB).
 */
@OptIn(UnstableApi::class)
class MarcyEqAudioProcessor : BaseAudioProcessor() {

    private data class Coeffs(
        val b0: Double = 1.0,
        val b1: Double = 0.0,
        val b2: Double = 0.0,
        val a1: Double = 0.0,
        val a2: Double = 0.0
    )

    private class EqConfigSnapshot(
        val enabled: Boolean,
        val preampDb: Float,
        val bandsDb: FloatArray,
        val version: Long
    )

    companion object {
        private val BAND_FREQS_HZ = doubleArrayOf(
            31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0
        )
        private const val FRAC_1_SQRT_2 = 0.7071067811865476
        private const val PEAKING_Q = 1.414
        private const val LIMITER_THRESH = 0.90
    }

    private val versionCounter = AtomicLong(1L)

    @Volatile
    private var pendingConfig = EqConfigSnapshot(
        enabled = false,
        preampDb = 0f,
        bandsDb = FloatArray(10),
        version = 1L
    )

    private var appliedVersion = -1L
    private var appliedSampleRate = 0
    private var currentEnabled = false
    private var preampLinear = 1.0
    private val coeffs = Array(10) { Coeffs() }

    private var z1 = DoubleArray(0)
    private var z2 = DoubleArray(0)

    private fun finiteCoerce(v: Float, min: Float, max: Float, fallback: Float = 0f): Float {
        return if (v.isFinite()) v.coerceIn(min, max) else fallback
    }

    @Synchronized
    fun updateConfig(enabled: Boolean, preampDb: Float, bandsDb: FloatArray) {
        val normalized = FloatArray(10) { idx ->
            if (idx < bandsDb.size) finiteCoerce(bandsDb[idx], -12f, 12f, 0f) else 0f
        }
        val ver = versionCounter.incrementAndGet()
        pendingConfig = EqConfigSnapshot(
            enabled = enabled,
            preampDb = finiteCoerce(preampDb, -12f, 12f, 0f),
            bandsDb = normalized,
            version = ver
        )
    }

    override fun onConfigure(inputAudioFormat: AudioProcessor.AudioFormat): AudioProcessor.AudioFormat {
        if (inputAudioFormat.channelCount <= 0 || inputAudioFormat.sampleRate <= 0) {
            return AudioProcessor.AudioFormat.NOT_SET
        }
        if (inputAudioFormat.encoding != C.ENCODING_PCM_16BIT &&
            inputAudioFormat.encoding != C.ENCODING_PCM_FLOAT
        ) {
            throw AudioProcessor.UnhandledAudioFormatException(inputAudioFormat)
        }

        val stateSize = inputAudioFormat.channelCount * 10
        if (z1.size != stateSize) {
            z1 = DoubleArray(stateSize)
            z2 = DoubleArray(stateSize)
        } else {
            z1.fill(0.0)
            z2.fill(0.0)
        }
        appliedVersion = -1L
        appliedSampleRate = inputAudioFormat.sampleRate
        return inputAudioFormat
    }

    override fun queueInput(inputBuffer: ByteBuffer) {
        val remaining = inputBuffer.remaining()
        if (remaining <= 0) return

        refreshCoeffsIfNeeded()

        val out = replaceOutputBuffer(remaining)
        if (!currentEnabled) {
            out.put(inputBuffer)
            out.flip()
            return
        }

        val channels = inputAudioFormat.channelCount.coerceAtLeast(1)
        when (inputAudioFormat.encoding) {
            C.ENCODING_PCM_16BIT -> {
                val bytesPerFrame = channels * 2
                val frames = inputBuffer.remaining() / bytesPerFrame
                for (f in 0 until frames) {
                    for (ch in 0 until channels) {
                        val sample = inputBuffer.getShort().toDouble() / 32768.0
                        val y = processSample(sample, ch)
                        val pcm = (y * 32767.0).toInt().coerceIn(Short.MIN_VALUE.toInt(), Short.MAX_VALUE.toInt())
                        out.putShort(pcm.toShort())
                    }
                }
                if (inputBuffer.hasRemaining()) {
                    out.put(inputBuffer)
                }
            }

            C.ENCODING_PCM_FLOAT -> {
                val bytesPerFrame = channels * 4
                val frames = inputBuffer.remaining() / bytesPerFrame
                for (f in 0 until frames) {
                    for (ch in 0 until channels) {
                        val sample = inputBuffer.getFloat().toDouble()
                        val y = processSample(sample, ch)
                        out.putFloat(y.toFloat())
                    }
                }
                if (inputBuffer.hasRemaining()) {
                    out.put(inputBuffer)
                }
            }

            else -> {
                out.put(inputBuffer)
            }
        }
        out.flip()
    }

    override fun onFlush() {
        z1.fill(0.0)
        z2.fill(0.0)
    }

    override fun onReset() {
        z1 = DoubleArray(0)
        z2 = DoubleArray(0)
        appliedVersion = -1L
        appliedSampleRate = 0
    }

    private fun refreshCoeffsIfNeeded() {
        val sr = inputAudioFormat.sampleRate.coerceAtLeast(8000)
        val snap = pendingConfig
        if (snap.version == appliedVersion && sr == appliedSampleRate) {
            return
        }
        val wasEnabled = currentEnabled
        appliedVersion = snap.version
        appliedSampleRate = sr
        currentEnabled = snap.enabled
        if (!wasEnabled && currentEnabled) {
            z1.fill(0.0)
            z2.fill(0.0)
        }
        preampLinear = 10.0.pow(snap.preampDb.toDouble() / 20.0)

        val srDouble = sr.toDouble()
        for (band in 0 until 10) {
            val gainDb = snap.bandsDb[band].toDouble()
            coeffs[band] = when (band) {
                0 -> lowShelf(srDouble, BAND_FREQS_HZ[0], gainDb)
                9 -> highShelf(srDouble, BAND_FREQS_HZ[9], gainDb)
                else -> peaking(srDouble, BAND_FREQS_HZ[band], PEAKING_Q, gainDb)
            }
        }
    }

    private fun processSample(input: Double, channel: Int): Double {
        var x = if (input.isFinite()) input * preampLinear else 0.0
        val base = channel * 10
        for (band in 0 until 10) {
            val idx = base + band
            val c = coeffs[band]
            val y = c.b0 * x + z1[idx]
            val nz1 = c.b1 * x - c.a1 * y + z2[idx]
            val nz2 = c.b2 * x - c.a2 * y
            if (y.isFinite() && nz1.isFinite() && nz2.isFinite()) {
                z1[idx] = if (abs(nz1) < 1e-18) 0.0 else nz1
                z2[idx] = if (abs(nz2) < 1e-18) 0.0 else nz2
                x = y
            } else {
                z1[idx] = 0.0
                z2[idx] = 0.0
                x = 0.0
            }
        }
        return softLimit(x)
    }

    private fun softLimit(x: Double): Double {
        if (!x.isFinite()) return 0.0
        val ax = abs(x)
        if (ax <= LIMITER_THRESH) return x
        val excess = (ax - LIMITER_THRESH) / (1.0 - LIMITER_THRESH)
        val limited = (LIMITER_THRESH + (1.0 - LIMITER_THRESH) * tanh(excess)).coerceAtMost(0.999)
        return if (x < 0.0) -limited else limited
    }

    private fun lowShelf(sampleRate: Double, freqHz: Double, gainDb: Double): Coeffs {
        if (abs(gainDb) < 0.01) return Coeffs()
        val freq = freqHz.coerceIn(10.0, sampleRate * 0.45)
        val a = 10.0.pow(gainDb / 40.0)
        val w0 = 2.0 * PI * freq / sampleRate
        val cosW0 = cos(w0)
        val sinW0 = sin(w0)
        val alpha = sinW0 * FRAC_1_SQRT_2
        val twoSqrtAAlpha = 2.0 * sqrt(a) * alpha

        val b0 = a * ((a + 1.0) - (a - 1.0) * cosW0 + twoSqrtAAlpha)
        val b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cosW0)
        val b2 = a * ((a + 1.0) - (a - 1.0) * cosW0 - twoSqrtAAlpha)
        val a0 = (a + 1.0) + (a - 1.0) * cosW0 + twoSqrtAAlpha
        val a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cosW0)
        val a2 = (a + 1.0) + (a - 1.0) * cosW0 - twoSqrtAAlpha

        return Coeffs(b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0)
    }

    private fun highShelf(sampleRate: Double, freqHz: Double, gainDb: Double): Coeffs {
        if (abs(gainDb) < 0.01) return Coeffs()
        val freq = freqHz.coerceIn(10.0, sampleRate * 0.45)
        val a = 10.0.pow(gainDb / 40.0)
        val w0 = 2.0 * PI * freq / sampleRate
        val cosW0 = cos(w0)
        val sinW0 = sin(w0)
        val alpha = sinW0 * FRAC_1_SQRT_2
        val twoSqrtAAlpha = 2.0 * sqrt(a) * alpha

        val b0 = a * ((a + 1.0) + (a - 1.0) * cosW0 + twoSqrtAAlpha)
        val b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cosW0)
        val b2 = a * ((a + 1.0) + (a - 1.0) * cosW0 - twoSqrtAAlpha)
        val a0 = (a + 1.0) - (a - 1.0) * cosW0 + twoSqrtAAlpha
        val a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cosW0)
        val a2 = (a + 1.0) - (a - 1.0) * cosW0 - twoSqrtAAlpha

        return Coeffs(b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0)
    }

    private fun peaking(sampleRate: Double, freqHz: Double, q: Double, gainDb: Double): Coeffs {
        if (abs(gainDb) < 0.01) return Coeffs()
        val freq = freqHz.coerceIn(10.0, sampleRate * 0.45)
        val a = 10.0.pow(gainDb / 40.0)
        val w0 = 2.0 * PI * freq / sampleRate
        val cosW0 = cos(w0)
        val sinW0 = sin(w0)
        val alpha = sinW0 / (2.0 * q)

        val b0 = 1.0 + alpha * a
        val b1 = -2.0 * cosW0
        val b2 = 1.0 - alpha * a
        val a0 = 1.0 + alpha / a
        val a1 = -2.0 * cosW0
        val a2 = 1.0 - alpha / a

        return Coeffs(b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0)
    }
}
