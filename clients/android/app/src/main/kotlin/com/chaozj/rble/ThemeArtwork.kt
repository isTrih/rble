package com.chaozj.rble

import android.animation.ValueAnimator
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Paint
import android.graphics.Rect
import android.util.LruCache
import androidx.compose.foundation.layout.Spacer
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.ClipOp
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlin.math.roundToInt

private fun ThemeMotion.matches(image: ImageBitmap) =
    columns in 1..2048 && width in 1..2048 && height in 1..2048 && delays.size in 2..36 &&
        image.width == columns * width && image.height == ((delays.size + columns - 1) / columns) * height

// Only fully opaque legacy covers need a cutout. Inspect every actual tile,
// ignoring empty atlas slots. Most transparent frames exit in the first strip.
// Called on the serialized decoder, never from composition or a draw callback.
private fun Bitmap.opaqueFrames(motion: ThemeMotion?): BooleanArray {
    val count = motion?.delays?.size ?: 1
    if (!hasAlpha()) return BooleanArray(count) { true }
    val w = motion?.width ?: width
    val h = motion?.height ?: height
    val columns = motion?.columns ?: 1
    val rows = minOf(h, 16384 / w)
    val pixels = IntArray(w * rows)
    return BooleanArray(count) { index ->
        val x = index % columns * w
        val y = index / columns * h
        for (row in 0 until h step rows) {
            val n = minOf(rows, h - row)
            getPixels(pixels, 0, w, x, y + row, w, n)
            for (i in 0 until w * n) if ((pixels[i] ushr 24) != 255) return@BooleanArray false
        }
        true
    }
}

// One decoder for verified, bounded PNGs. A long thread of matching
// decorations shares each sprite sheet and never allocates per-frame bitmaps.
internal object ArtBitmaps {
    class Entry(val image: ImageBitmap, val opaque: BooleanArray? = null, val sheet: ThemeMotion? = null)
    private val decoder = Dispatchers.IO.limitedParallelism(1)
    private val images = object : LruCache<String, Entry>(24 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Entry) = value.image.width * value.image.height * 4
    }
    @Volatile private var epoch = 0
    fun clear() {
        epoch++
        images.evictAll()
    }
    fun cached(path: String, profile: Boolean, motion: ThemeMotion?) = images[path]?.takeIf {
        !profile || (it.opaque != null && it.sheet == motion)
    }
    private fun decode(path: String): ImageBitmap? {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(path, options)
        if (options.outWidth !in 1..2048 || options.outHeight !in 1..2048) return null
        return BitmapFactory.decodeFile(path)?.asImageBitmap()
    }
    suspend fun get(path: String, profile: Boolean, motion: ThemeMotion?): Entry? {
        val current = epoch
        return withContext(decoder) {
            if (current != epoch) return@withContext null
            cached(path, profile, motion)?.let { return@withContext it }
            val image = images[path]?.image ?: decode(path) ?: return@withContext null
            if (motion != null && !motion.matches(image)) return@withContext null
            val entry = if (profile) Entry(image, image.asAndroidBitmap().opaqueFrames(motion), motion) else Entry(image)
            if (current != epoch) return@withContext null
            images.put(path, entry)
            entry
        }
    }
}

@Composable
private fun localImage(path: String?, profile: Boolean, motion: ThemeMotion? = null): ArtBitmaps.Entry? {
    if (path == null) return null
    return key(path, profile, motion) {
        val entry by produceState(ArtBitmaps.cached(path, profile, motion)) {
            if (value == null) value = ArtBitmaps.get(path, profile, motion)
        }
        entry
    }
}

// Every source must retain at least a one-pixel stretchable center.
internal fun sliceAxis(start: Int, end: Int, scale: Float, length: Int): IntArray {
    if (length <= 0) return intArrayOf(0, 0, 0, 0)
    val left = (start * scale).roundToInt().coerceIn(0, length - 1)
    val right = (end * scale).roundToInt().coerceIn(0, length - left - 1)
    return intArrayOf(0, left, length - right, length)
}

@Composable
internal fun ThemeArtwork(path: String, modifier: Modifier, animation: ThemeMotion? = null, alpha: Float = 1f,
    looping: Boolean = true, cover: Boolean = true, insets: List<Int> = emptyList(),
    sourceWidth: Int = 1, sourceHeight: Int = 1, contain: Boolean = false, bubbleScale: Float = 1f,
    regions: FixedRegions? = null, frameOutsets: FrameOutsets = FrameOutsets.None) {
    val active by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    if (active < Lifecycle.State.STARTED) return
    val profile = bubbleScale == 0f && insets.size == 4
    val still = localImage(path, profile)
    val motion = animation?.takeIf {
        active == Lifecycle.State.RESUMED && ValueAnimator.areAnimatorsEnabled() &&
            it.delays.size in 2..36 && it.columns > 0 && it.width > 0 && it.height > 0
    }
    val sheet = localImage(motion?.path, profile, motion)?.takeIf { motion?.matches(it.image) == true }
    val frame = remember(motion) { mutableIntStateOf(0) }
    if (sheet != null && motion != null) {
        LaunchedEffect(motion, looping) {
            while (looping || frame.intValue + 1 < motion.delays.size) {
                delay(motion.delays[frame.intValue].coerceAtLeast(100))
                frame.intValue = (frame.intValue + 1) % motion.delays.size
            }
        }
    }
    val loaded = sheet ?: still ?: return
    val picture = loaded.image
    val sprite = if (sheet != null) motion else null
    val w = sprite?.width ?: picture.width
    val h = sprite?.height ?: picture.height
    // Only the origin depends on the current frame. Calculate the nine-slice
    // rectangles on layout or asset changes, never on the animation clock.
    Spacer(modifier.drawWithCache {
        val width = size.width.roundToInt()
        val height = size.height.roundToInt()
        if (width < 1 || height < 1) return@drawWithCache onDrawBehind {}
        fun origin(): IntOffset = if (sprite != null) IntOffset(frame.intValue % sprite.columns * w,
            frame.intValue / sprite.columns * h) else IntOffset.Zero
        if (insets.size == 4 && sourceWidth > 0 && sourceHeight > 0) {
            val rects = if (regions != null) {
                val plan = regions.layout(insets, sourceWidth, sourceHeight, bubbleScale,
                    width / density, height / density, w, h)
                slicePixels(plan, width, height, density)
            } else {
                val (top, right, bottom, left) = insets
                val x = sliceAxis(left, right, w.toFloat() / sourceWidth, w)
                val y = sliceAxis(top, bottom, h.toFloat() / sourceHeight, h)
                val dx = destinationAxis(left, right, x, density * bubbleScale, width)
                val dy = destinationAxis(top, bottom, y, density * bubbleScale, height)
                IntArray(9 * 8).also { data ->
                    for (row in 0..2) for (col in 0..2) {
                        val i = (row * 3 + col) * 8
                        data[i] = x[col]; data[i+1] = y[row]
                        data[i+2] = x[col+1]; data[i+3] = y[row+1]
                        data[i+4] = dx[col]; data[i+5] = dy[row]
                        data[i+6] = dx[col+1]; data[i+7] = dy[row+1]
                    }
                }
            }
            // Draw shared integer bounds with square edges. Antialiasing each
            // patch separately exposes the background along translucent joins.
            val bitmap = picture.asAndroidBitmap()
            val opacity = (alpha.coerceIn(0f, 1f) * 255).roundToInt()
            val paint = Paint(Paint.FILTER_BITMAP_FLAG).apply {
                isAntiAlias = false
                setAlpha(opacity)
            }
            val source = Rect()
            val target = Rect()
            fun border(value: Int) = ((value + 6) * density).roundToInt().toFloat()
            onDrawBehind {
                val offset = origin()
                fun patches() = drawIntoCanvas { canvas ->
                    for (i in rects.indices step 8) {
                        source.set(offset.x + rects[i], offset.y + rects[i+1],
                            offset.x + rects[i+2], offset.y + rects[i+3])
                        target.set(rects[i+4], rects[i+5], rects[i+6], rects[i+7])
                        if (source.isEmpty || target.isEmpty) continue
                        // One-pixel stretch strips cannot borrow adjacent texels.
                        paint.isFilterBitmap = source.width() > 1 && source.height() > 1
                        canvas.nativeCanvas.drawBitmap(bitmap, source, target, paint)
                    }
                }
                // Preserve the opening in older solid (nontransparent) frames.
                if (profile && loaded.opaque?.get(if (sprite == null) 0 else frame.intValue) == true) {
                    clipRect(border(frameOutsets.left), border(frameOutsets.top),
                        size.width - border(frameOutsets.right), size.height - border(frameOutsets.bottom),
                        clipOp = ClipOp.Difference) { patches() }
                } else patches()
            }
        } else {
            val scale = if (contain) minOf(size.width / w, size.height / h) else maxOf(size.width / w, size.height / h)
            val dest = if (cover || contain) IntSize(maxOf(1, (w * scale).roundToInt()), maxOf(1, (h * scale).roundToInt()))
                else IntSize(width, height)
            val offset = IntOffset((width - dest.width) / 2, (height - dest.height) / 2)
            onDrawBehind {
                clipRect {
                    drawImage(picture, srcOffset = origin(), srcSize = IntSize(w, h),
                        dstOffset = offset, dstSize = dest, alpha = alpha)
                }
            }
        }
    })
}

// Rust returns the minimum width/height followed by source pixels and shared
// destination edges in dp. A small preview can be below that minimum. Fit
// the full plan into the available rectangle before snapping its endpoints.
private fun slicePixels(plan: FloatArray, width: Int, height: Int, density: Float): IntArray {
    if (plan.size < 10) return IntArray(0)
    val x = width / maxOf(plan[0], width / density)
    val y = height / maxOf(plan[1], height / density)
    return IntArray(plan.size - 2) { i ->
        val value = plan[i + 2]
        when (i % 8) {
            4, 6 -> (value * x).roundToInt().coerceIn(0, width)
            5, 7 -> (value * y).roundToInt().coerceIn(0, height)
            else -> value.roundToInt()
        }
    }
}

// A cap rounded away by the decoder cannot cover a strip of the destination.
internal fun destinationAxis(start: Int, end: Int, source: IntArray, density: Float, length: Int): IntArray {
    val left = if (source[1] == 0) 0 else start
    val right = if (source[2] == source[3]) 0 else end
    return sliceAxis(left, right, density, length)
}
