package com.chaozj.rble

import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Handler
import android.os.HandlerThread
import android.os.Process
import androidx.compose.ui.unit.IntRect
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.UnstableApi
import androidx.media3.effect.FrameDropEffect
import androidx.media3.effect.Presentation
import androidx.media3.transformer.AudioEncoderSettings
import androidx.media3.transformer.Composition
import androidx.media3.transformer.DefaultEncoderFactory
import androidx.media3.transformer.EditedMediaItem
import androidx.media3.transformer.Effects
import androidx.media3.transformer.ExportException
import androidx.media3.transformer.ExportResult
import androidx.media3.transformer.Transformer
import androidx.media3.transformer.VideoEncoderSettings
import java.io.File
import java.io.InputStream
import kotlin.math.roundToInt
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.json.JSONObject

private const val MIB = 1024 * 1024

/** Device-local, single-file work. Copy the picker URI once with a hard
 * limit, even if its provider cannot report a length. No shared storage. */
internal suspend fun copyPicked(input: InputStream, raw: File, maximumMiB: Int): File {
    val ceiling = maximumMiB * MIB
    raw.outputStream().use { dst ->
        val buffer = ByteArray(64 * 1024)
        var length = 0
        while (true) {
            currentCoroutineContext().ensureActive()
            val count = input.read(buffer)
            if (count < 0) break
            length += count
            require(length <= ceiling)
            dst.write(buffer, 0, count)
        }
        require(length > 0)
    }
    return raw
}

internal suspend fun prepareMedia(context: Context, dir: File, input: InputStream, movie: Boolean,
    crop: (suspend (AvatarCrop) -> IntRect)? = null): JSONObject {
    val raw = copyPicked(input, File(dir, if (movie) "input.mp4" else "input.image"), if (movie) 256 else 64)
    if (movie) return prepareMovie(context, raw, dir)
    val image = ImageDecoder.decodeBitmap(ImageDecoder.createSource(raw)) { decoder, info, _ ->
        val w = info.size.width
        val h = info.size.height
        require(w in 1..32768 && h in 1..32768 && w.toLong() * h <= 120_000_000)
        val scale = minOf(1.0, 2560.0 / maxOf(w, h))
        decoder.setTargetSize(maxOf(1, (w * scale).toInt()), maxOf(1, (h * scale).toInt()))
        decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
    }
    val photo = if (crop == null) image else {
        val area = crop(AvatarCrop(image))
        currentCoroutineContext().ensureActive()
        Bitmap.createBitmap(image, area.left, area.top, area.width, area.height)
    }
    val path = File(dir, "photo")
    try {
        // Rust produces the single lossy WebP. This private copy preserves alpha.
        path.outputStream().use { require(photo.compress(Bitmap.CompressFormat.PNG, 100, it)) }
    } finally {
        // A preview may still be referenced by the Android render thread.
        if (crop == null || photo !== image) photo.recycle()
    }
    return obj("path" to path.absolutePath)
}

private data class Dimensions(
    val width: Int, val height: Int, val duration: Int, val audio: Boolean, val frameRate: Float
)

private fun MediaMetadataRetriever.dimensions(): Dimensions {
    fun number(key: Int) = extractMetadata(key)?.toIntOrNull() ?: 0
    val angle = number(MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)
    require(angle == 0 || angle == 90 || angle == 180 || angle == 270)
    val w = number(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)
    val h = number(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)
    val length = number(MediaMetadataRetriever.METADATA_KEY_DURATION)
    require(w in 1..8192 && h in 1..8192 && w * h <= 40_000_000 && length in 1..3_600_000)
    val audio = extractMetadata(MediaMetadataRetriever.METADATA_KEY_HAS_AUDIO) == "yes"
    val frames = number(MediaMetadataRetriever.METADATA_KEY_VIDEO_FRAME_COUNT)
    val fps = if (frames > 0) frames * 1000f / length else
        extractMetadata(MediaMetadataRetriever.METADATA_KEY_CAPTURE_FRAMERATE)?.toFloatOrNull() ?: 0f
    return if (angle % 180 == 0) Dimensions(w, h, length, audio, fps) else Dimensions(h, w, length, audio, fps)
}

@androidx.annotation.OptIn(UnstableApi::class)
private suspend fun prepareMovie(context: Context, raw: File, dir: File): JSONObject {
    val clip = File(dir, "video.mp4")
    val poster = File(dir, "poster.png")
    val original = MediaMetadataRetriever().use { reader ->
        reader.setDataSource(raw.absolutePath)
        reader.dimensions()
    }
    // Media3 binds start, completion and cancellation to one Looper. Keep
    // codec initialization and cleanup off the UI and voice threads.
    val worker = HandlerThread("rble-video", Process.THREAD_PRIORITY_BACKGROUND).apply { start() }
    try {
        withContext(Handler(worker.looper).asCoroutineDispatcher()) {
            val long = maxOf(original.width, original.height)
            val short = minOf(original.width, original.height)
            val factor = minOf(1.0, 1280.0 / long, 720.0 / short)
            fun even(side: Int) = maxOf(2, (side * factor / 2).roundToInt() * 2)
            val width = even(original.width)
            val height = even(original.height)
            val effects = buildList {
                if (factor < 1.0) add(Presentation.createForWidthAndHeight(width, height, Presentation.LAYOUT_SCALE_TO_FIT))
                if (original.frameRate > 30.5f) add(FrameDropEffect.createDefaultFrameDropEffect(30f))
            }
            val item = EditedMediaItem.Builder(MediaItem.fromUri(Uri.fromFile(raw)))
                .setEffects(Effects(emptyList(), effects)).build()
            // Non-default settings force encoding even for AVC/AAC inputs.
            val bytesBudget = 240L * MIB * 8000 / original.duration - 96_000
            val bitrate = minOf(bytesBudget, (width * height * 2L).coerceIn(350_000, 1_900_000)).toInt()
            val encoder = DefaultEncoderFactory.Builder(context)
                .setCodecPriority(C.PRIORITY_PROCESSING_BACKGROUND)
                .setRequestedVideoEncoderSettings(VideoEncoderSettings.Builder()
                    .setBitrate(bitrate).setEncoderPerformanceParameters(30, 1).build())
                .setRequestedAudioEncoderSettings(AudioEncoderSettings.Builder().setBitrate(96_000).build())
                .build()
            val done = CompletableDeferred<ExportResult>()
            val exporter = Transformer.Builder(context)
                .setLooper(worker.looper).setUsePlatformDiagnostics(false)
                .setVideoMimeType(MimeTypes.VIDEO_H264).setAudioMimeType(MimeTypes.AUDIO_AAC)
                .videoEncoder(encoder, poster)
                .addListener(object : Transformer.Listener {
                    override fun onCompleted(composition: Composition, result: ExportResult) {
                        done.complete(result)
                    }
                    override fun onError(composition: Composition, result: ExportResult, error: ExportException) {
                        done.completeExceptionally(error)
                    }
                }).build()
            try {
                exporter.start(item, clip.absolutePath)
                val result = withTimeout((original.duration * 3L + 30000).coerceIn(90000, 3600000)) { done.await() }
                require(result.videoConversionProcess == ExportResult.CONVERSION_PROCESS_TRANSCODED &&
                    result.videoMimeType == MimeTypes.VIDEO_H264 && result.videoFrameCount > 0)
                if (original.audio) require(result.audioMimeType == MimeTypes.AUDIO_AAC)
            } finally {
                if (!done.isCompleted) exporter.cancel()
            }
        }
    } finally { worker.quitSafely() }
    require(clip.length() in 1..256L * MIB)
    val info = MediaMetadataRetriever().use { reader ->
        reader.setDataSource(clip.absolutePath)
        val result = reader.dimensions()
        require(kotlin.math.abs(result.duration - original.duration) <= 1000 && (!original.audio || result.audio))
        if (!poster.isFile) {
            val edge = minOf(640, maxOf(result.width, result.height))
            val image = requireNotNull(reader.getScaledFrameAtTime(0, MediaMetadataRetriever.OPTION_CLOSEST_SYNC, edge, edge))
            try {
                poster.outputStream().use { require(image.compress(Bitmap.CompressFormat.PNG, 100, it)) }
            } finally { image.recycle() }
        }
        obj("width" to result.width, "height" to result.height,
            "duration_ms" to result.duration, "poster" to poster.absolutePath)
    }
    return obj("path" to clip.absolutePath, "info" to info)
}
