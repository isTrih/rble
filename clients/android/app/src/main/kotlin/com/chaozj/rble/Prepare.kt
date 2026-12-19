package com.chaozj.rble

import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.media.MediaCodec
import android.media.MediaExtractor
import android.media.MediaFormat
import android.media.MediaMetadataRetriever
import android.media.MediaMuxer
import java.io.File
import java.io.InputStream
import java.nio.ByteBuffer
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import org.json.JSONObject

private const val MIB = 1024 * 1024

/** Device-local, single-file work. Copy the picker URI once with a hard
 * limit, even if its provider cannot report a length. No shared storage. */
internal suspend fun prepareMedia(dir: File, input: InputStream, movie: Boolean): JSONObject {
    val raw = File(dir, if (movie) "input.mp4" else "input.image")
    val ceiling = (if (movie) 256 else 64) * MIB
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
    if (movie) return prepareMovie(raw, dir)
    val image = ImageDecoder.decodeBitmap(ImageDecoder.createSource(raw)) { decoder, info, _ ->
        val w = info.size.width
        val h = info.size.height
        require(w in 1..32768 && h in 1..32768 && w.toLong() * h <= 120_000_000)
        val scale = minOf(1.0, 4096.0 / maxOf(w, h))
        decoder.setTargetSize(maxOf(1, (w * scale).toInt()), maxOf(1, (h * scale).toInt()))
        decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
    }
    val path = File(dir, "photo")
    try {
        val format = if (image.hasAlpha()) Bitmap.CompressFormat.PNG else Bitmap.CompressFormat.JPEG
        path.outputStream().use { require(image.compress(format, 95, it)) }
    } finally { image.recycle() }
    return obj("path" to path.absolutePath)
}

private suspend fun prepareMovie(raw: File, dir: File): JSONObject {
    val clip = File(dir, "video.mp4")
    val poster = File(dir, "poster.jpg")
    val info = MediaMetadataRetriever().use { reader ->
        reader.setDataSource(raw.absolutePath)
        fun number(key: Int) = reader.extractMetadata(key)?.toIntOrNull() ?: 0
        val angle = number(MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)
        require(angle in listOf(0, 90, 180, 270))
        val w = number(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)
        val h = number(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)
        val length = number(MediaMetadataRetriever.METADATA_KEY_DURATION)
        require(w in 1..8192 && h in 1..8192 && w * h <= 40_000_000 && length in 1..3_600_000)
        val width = if (angle % 180 == 0) w else h
        val height = if (angle % 180 == 0) h else w
        val edge = minOf(640, maxOf(w, h))
        val image = requireNotNull(reader.getScaledFrameAtTime(0, MediaMetadataRetriever.OPTION_CLOSEST_SYNC, edge, edge))
        try {
            poster.outputStream().use { require(image.compress(Bitmap.CompressFormat.JPEG, 92, it)) }
        } finally { image.recycle() }
        remux(raw, clip, angle)
        obj("width" to width, "height" to height, "duration_ms" to length, "poster" to poster.absolutePath)
    }
    return obj("path" to clip.absolutePath, "info" to info)
}

// Keep only the first video and audio streams. Avoid decoding and encoding
// entire clips during a call. Rust verifies the resulting MP4 and frontloads
// the index before signing. Do not carry location or container metadata over.
private suspend fun remux(source: File, destination: File, angle: Int) {
    val input = MediaExtractor()
    try {
        input.setDataSource(source.absolutePath)
        val muxer = MediaMuxer(destination.absolutePath, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
        try {
            val tracks = mutableMapOf<Int, Int>()
            val kinds = mutableSetOf<String>()
            for (index in 0 until input.trackCount) {
                val format = input.getTrackFormat(index)
                val mime = format.getString(MediaFormat.KEY_MIME) ?: continue
                val kind = mime.substringBefore('/')
                if (kind !in listOf("audio", "video") || !kinds.add(kind)) continue
                tracks[index] = muxer.addTrack(format)
                input.selectTrack(index)
            }
            require("video" in kinds)
            muxer.setOrientationHint(angle)
            muxer.start()
            val meta = MediaCodec.BufferInfo()
            var buffer = ByteBuffer.allocateDirect(256 * 1024)
            while (input.sampleTrackIndex >= 0) {
                currentCoroutineContext().ensureActive()
                val count = input.sampleSize
                require(count in 1..(16 * MIB).toLong())
                if (buffer.capacity() < count) buffer = ByteBuffer.allocateDirect(count.toInt())
                buffer.clear()
                val bytes = input.readSampleData(buffer, 0)
                require(bytes.toLong() == count && input.sampleFlags and MediaExtractor.SAMPLE_FLAG_ENCRYPTED == 0)
                val flags = if (input.sampleFlags and MediaExtractor.SAMPLE_FLAG_SYNC != 0)
                    MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                meta.set(0, bytes, input.sampleTime, flags)
                muxer.writeSampleData(tracks.getValue(input.sampleTrackIndex), buffer, meta)
                if (!input.advance()) break
            }
            muxer.stop()
        } finally { muxer.release() }
    } finally { input.release() }
}
