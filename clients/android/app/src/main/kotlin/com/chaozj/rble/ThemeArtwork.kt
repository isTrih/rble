package com.chaozj.rble

import android.animation.ValueAnimator
import android.graphics.BitmapFactory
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
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlin.math.roundToInt

// One decoder for verified, bounded PNGs. A long thread of matching
// decorations shares each sprite sheet and never allocates per-frame bitmaps.
internal object ArtBitmaps {
    private val decoder = Dispatchers.IO.limitedParallelism(1)
    private val images = object : LruCache<String, ImageBitmap>(24 * 1024 * 1024) {
        override fun sizeOf(key: String, value: ImageBitmap) = value.width * value.height * 4
    }
    @Volatile private var epoch = 0
    fun clear() {
        epoch++
        images.evictAll()
    }
    fun cached(path: String) = images[path]
    suspend fun get(path: String): ImageBitmap? {
        val current = epoch
        return withContext(decoder) {
            if (current != epoch) return@withContext null
            images[path]?.let { return@withContext it }
            val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(path, options)
            if (options.outWidth !in 1..2048 || options.outHeight !in 1..2048) return@withContext null
            val bitmap = BitmapFactory.decodeFile(path)?.asImageBitmap() ?: return@withContext null
            if (current == epoch) images.put(path, bitmap)
            bitmap
        }
    }
}

@Composable
private fun localImage(path: String?): ImageBitmap? {
    if (path == null) return null
    val image by produceState(ArtBitmaps.cached(path), path) {
        if (value == null) value = ArtBitmaps.get(path)
    }
    return image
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
    regions: FixedRegions? = null, frameOutset: Int = 0) {
    val active by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    if (active < Lifecycle.State.STARTED) return
    val still = key(path) { localImage(path) }
    val motion = animation?.takeIf {
        active == Lifecycle.State.RESUMED && ValueAnimator.areAnimatorsEnabled() &&
            it.delays.size in 2..36 && it.columns > 0 && it.width > 0 && it.height > 0
    }
    val sheet = key(motion?.path) { localImage(motion?.path) }?.takeIf {
        motion != null && it.width == motion.columns * motion.width &&
            it.height == ((motion.delays.size + motion.columns - 1) / motion.columns) * motion.height
    }
    val frame = remember(motion) { mutableIntStateOf(0) }
    if (sheet != null && motion != null) {
        LaunchedEffect(motion, looping) {
            while (looping || frame.intValue + 1 < motion.delays.size) {
                delay(motion.delays[frame.intValue].coerceAtLeast(100))
                frame.intValue = (frame.intValue + 1) % motion.delays.size
            }
        }
    }
    val picture = sheet ?: still ?: return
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
        if (regions != null && insets.size == 4) {
            val plan = regions.layout(insets, sourceWidth, sourceHeight, bubbleScale,
                size.width / density, size.height / density, w, h)
            val rects = IntArray(plan.size)
            for (i in 2 until plan.size) {
                rects[i] = (plan[i] * if ((i - 2) % 8 < 4) 1f else density).roundToInt()
            }
            // Old solid profile art must not paint over the name and actions.
            val border = if (bubbleScale == 0f && android.graphics.Color.alpha(
                picture.asAndroidBitmap().getPixel(w / 2, h / 2)) > 100) (frameOutset + 6) * density else 0f
            onDrawBehind {
                val offset = origin()
                fun patches() {
                    for (i in 2 until rects.size step 8) {
                        val src = IntSize(rects[i+2] - rects[i], rects[i+3] - rects[i+1])
                        val dst = IntSize(rects[i+6] - rects[i+4], rects[i+7] - rects[i+5])
                        if (src.width > 0 && src.height > 0 && dst.width > 0 && dst.height > 0) {
                            drawImage(picture, srcOffset = offset + IntOffset(rects[i], rects[i+1]), srcSize = src,
                                dstOffset = IntOffset(rects[i+4], rects[i+5]), dstSize = dst, alpha = alpha)
                        }
                    }
                }
                if (border > 0f) clipRect(border, border, size.width - border, size.height - border,
                    clipOp = ClipOp.Difference) { patches() }
                else patches()
            }
        } else if (insets.size == 4 && sourceWidth > 0 && sourceHeight > 0) {
            val (top, right, bottom, left) = insets
            val x = sliceAxis(left, right, w.toFloat() / sourceWidth, w)
            val y = sliceAxis(top, bottom, h.toFloat() / sourceHeight, h)
            val scale = density * bubbleScale
            val dx = destinationAxis(left, right, x, scale, width)
            val dy = destinationAxis(top, bottom, y, scale, height)
            onDrawBehind {
                val offset = origin()
                for (col in 0..2) for (row in 0..2) {
                    val src = IntSize(x[col + 1] - x[col], y[row + 1] - y[row])
                    val dst = IntSize(dx[col + 1] - dx[col], dy[row + 1] - dy[row])
                    if (src.width > 0 && src.height > 0 && dst.width > 0 && dst.height > 0) {
                        drawImage(picture, srcOffset = offset + IntOffset(x[col], y[row]), srcSize = src,
                            dstOffset = IntOffset(dx[col], dy[row]), dstSize = dst, alpha = alpha)
                    }
                }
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

// A cap rounded away by the decoder cannot cover a strip of the destination.
internal fun destinationAxis(start: Int, end: Int, source: IntArray, density: Float, length: Int): IntArray {
    val left = if (source[1] == 0) 0 else start
    val right = if (source[2] == source[3]) 0 else end
    return sliceAxis(left, right, density, length)
}
