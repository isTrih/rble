package com.chaozj.rble

import android.graphics.Bitmap
import android.graphics.Matrix
import android.graphics.PixelFormat
import android.media.Image
import android.media.ImageReader
import android.media.ImageWriter
import android.media.metrics.LogSessionId
import android.os.Build
import androidx.core.graphics.createBitmap
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.ExperimentalApi
import androidx.media3.common.util.UnstableApi
import androidx.media3.transformer.Codec
import androidx.media3.transformer.EncoderSelector
import androidx.media3.transformer.Transformer
import java.io.File
import java.nio.ByteBuffer

@androidx.annotation.OptIn(UnstableApi::class, ExperimentalApi::class)
internal fun Transformer.Builder.videoEncoder(factory: Codec.EncoderFactory, poster: File): Transformer.Builder {
    // DEFAULT excludes software codecs when hardware can encode AVC.
    if (Build.VERSION.SDK_INT != 29 ||
        EncoderSelector.DEFAULT.selectEncoderInfos(MimeTypes.VIDEO_H264).none { it.name == AOSP_AVC }) {
        return setEncoderFactory(factory)
    }
    // Keep at most one frame in flight so that the reader never drops one.
    // Render portrait video upright to give the poster the same orientation.
    return experimentalSetMaxFramesInEncoder(1)
        .setPortraitEncodingEnabled(true)
        .setEncoderFactory(Android10Encoder(factory, poster))
}

private const val AOSP_AVC = "c2.android.avc.encoder"

// AOSP Q's software AVC encoder can return a 1x1 GPU input surface without
// CPU read access. Keep Media3's format selection and hardware path.
@androidx.annotation.OptIn(UnstableApi::class)
private class Android10Encoder(private val factory: Codec.EncoderFactory, private val poster: File) :
    Codec.EncoderFactory by factory {
    override fun createForVideoEncoding(format: Format, logSessionId: LogSessionId?): Codec {
        val codec = factory.createForVideoEncoding(format, logSessionId)
        if (codec.name != AOSP_AVC) return codec
        return try {
            ReadableFrames(codec, poster)
        } catch (e: RuntimeException) {
            codec.release()
            throw e
        }
    }
}

// Render into correctly sized, CPU-readable buffers. Move ownership to the
// software encoder without copying frame bytes. Media3 polls the format
// before the first sample, then the output buffer. EOS can run on the GL thread.
@androidx.annotation.OptIn(UnstableApi::class)
private class ReadableFrames(private val codec: Codec, private val poster: File) : Codec by codec {
    private var first = true
    private val reader = ImageReader.newInstance(codec.configurationFormat.width, codec.configurationFormat.height,
        PixelFormat.RGBA_8888, 2)
    private val writer = try {
        ImageWriter.newInstance(codec.inputSurface, 2, PixelFormat.RGBA_8888)
    } catch (e: RuntimeException) {
        reader.close()
        throw e
    }
    override fun getInputSurface() = reader.surface

    @Synchronized private fun forward() {
        reader.acquireNextImage()?.use {
            if (first) {
                it.writePoster(poster)
                first = false
            }
            writer.queueInputImage(it)
        }
    }

    override fun getOutputFormat(): Format? {
        forward()
        return codec.outputFormat
    }

    override fun getOutputBuffer(): ByteBuffer? {
        forward()
        return codec.outputBuffer
    }

    override fun signalEndOfInputStream() {
        forward()
        codec.signalEndOfInputStream()
    }

    @Synchronized override fun release() {
        writer.close()
        reader.close()
        codec.release()
    }
}

// The Android 10 software decoder occasionally returns a solid green bitmap
// for a valid video. Save only the first rendered frame before handing it off.
private fun Image.writePoster(poster: File) {
    val plane = planes.single()
    require(plane.pixelStride == 4)
    val padded = createBitmap(plane.rowStride / 4, height)
    try {
        padded.copyPixelsFromBuffer(plane.buffer)
        val scale = minOf(1f, 640f / maxOf(width, height))
        val matrix = Matrix().apply { setScale(scale, scale) }
        val image = Bitmap.createBitmap(padded, 0, 0, width, height, matrix, true)
        try {
            poster.outputStream().use { require(image.compress(Bitmap.CompressFormat.PNG, 100, it)) }
        } finally { if (image !== padded) image.recycle() }
    } finally { padded.recycle() }
}
