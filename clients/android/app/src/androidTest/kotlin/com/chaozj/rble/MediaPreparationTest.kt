package com.chaozj.rble

import android.graphics.BitmapFactory
import android.graphics.Color
import android.media.MediaExtractor
import android.media.MediaFormat
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.nio.file.Files
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Test

internal fun checkCompressedSample(video: File, original: File, portrait: Boolean = false) {
    check(video.length() in 1 until original.length())
    val extractor = MediaExtractor()
    try {
        extractor.setDataSource(video.absolutePath)
        val tracks = (0 until extractor.trackCount).associateBy {
            extractor.getTrackFormat(it).getString(MediaFormat.KEY_MIME)
        }
        val avc = tracks.getValue(MediaFormat.MIMETYPE_VIDEO_AVC)
        val aac = tracks.getValue(MediaFormat.MIMETYPE_AUDIO_AAC)
        val videoFormat = extractor.getTrackFormat(avc)
        val rotated = videoFormat.getInteger(MediaFormat.KEY_ROTATION, 0) % 180 != 0
        check(videoFormat.getInteger(MediaFormat.KEY_WIDTH) == if (portrait != rotated) 720 else 1280)
        check(videoFormat.getInteger(MediaFormat.KEY_HEIGHT) == if (portrait != rotated) 1280 else 720)
        for (track in listOf(avc, aac)) {
            check(extractor.getTrackFormat(track).getLong(MediaFormat.KEY_DURATION) in 900_000..1_100_000L)
        }
        extractor.selectTrack(avc)
        val times = mutableSetOf<Long>()
        while (extractor.sampleTime >= 0) {
            times.add(extractor.sampleTime)
            if (!extractor.advance()) break
        }
        check(times.size == 30 && times.max() - times.min() in 960_000..970_000L)
    } finally { extractor.release() }
}

/** Exercise the platform encoder independently of the voice or storage lab.
 * The host supplies the same one-second 1080p AVC/AAC sample as VoiceTest. */
class MediaPreparationTest {
    @Test fun compressBeforeUpload() = checkClip(portrait = false)
    @Test fun rotatedPhoneClip() = checkClip(portrait = true)

    private fun checkClip(portrait: Boolean) = runBlocking(Dispatchers.IO) {
        val app = InstrumentationRegistry.getInstrumentation().targetContext
        val clip = File(app.noBackupFilesDir, if (portrait) "qa-media-portrait" else "qa-media-clip")
        check(BuildConfig.DEBUG && clip.isFile)
        val dir = Files.createTempDirectory(app.cacheDir.toPath(), "clip-test").toFile()
        try {
            val result = clip.inputStream().use { prepareMedia(app, dir, it, true) }
            val video = File(result.getString("path"))
            checkCompressedSample(video, clip, portrait)
            val info = result.getJSONObject("info")
            check(info.getInt("width") == if (portrait) 720 else 1280)
            check(info.getInt("height") == if (portrait) 1280 else 720)
            check(info.getInt("duration_ms") in 900..1100)
            val poster = checkNotNull(BitmapFactory.decodeFile(info.getString("poster")))
            try {
                val bars = (1..11 step 2).map {
                    if (portrait) poster.getPixel(poster.width / 2, poster.height * it / 12)
                    else poster.getPixel(poster.width * it / 12, poster.height / 2)
                }
                val colors = listOf(Color.RED, Color.GREEN, Color.YELLOW, Color.BLUE, Color.MAGENTA, Color.CYAN)
                for ((pixel, expected) in bars.zip(if (portrait) colors.reversed() else colors)) {
                    check(kotlin.math.abs(Color.red(pixel) - Color.red(expected)) < 80)
                    check(kotlin.math.abs(Color.green(pixel) - Color.green(expected)) < 80)
                    check(kotlin.math.abs(Color.blue(pixel) - Color.blue(expected)) < 80)
                }
            } finally { poster.recycle() }
        } finally {
            dir.deleteRecursively()
        }
    }
}
