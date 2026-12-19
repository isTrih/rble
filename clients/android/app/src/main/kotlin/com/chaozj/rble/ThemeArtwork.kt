package com.chaozj.rble

import android.animation.ValueAnimator
import android.graphics.BitmapFactory
import androidx.compose.foundation.Canvas
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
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

@Composable
private fun localImage(path: String?): ImageBitmap? {
    val image by produceState<ImageBitmap?>(null, path) {
        value = null
        if (path == null) return@produceState
        value = withContext(Dispatchers.IO) {
            val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(path, options)
            if (options.outWidth !in 1..2048 || options.outHeight !in 1..2048) null
            else BitmapFactory.decodeFile(path)?.asImageBitmap()
        }
    }
    return image
}

@Composable
internal fun ThemeArtwork(path: String, modifier: Modifier, animation: ThemeMotion? = null, alpha: Float = 1f) {
    val active by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    if (active < Lifecycle.State.STARTED) return
    val still = key(path) { localImage(path) }
    val motion = animation?.takeIf {
        active == Lifecycle.State.RESUMED && ValueAnimator.areAnimatorsEnabled() &&
            it.delays.size in 2..36 && it.columns > 0 && it.width > 0 && it.height > 0
    }
    val sheet = key(motion?.path) { localImage(motion?.path) }
    val frame = remember(motion) { mutableIntStateOf(0) }
    if (sheet != null && motion != null) {
        LaunchedEffect(motion) {
            while (true) {
                delay(motion.delays[frame.intValue].coerceAtLeast(100))
                frame.intValue = (frame.intValue + 1) % motion.delays.size
            }
        }
    }
    Canvas(modifier) {
        val picture = sheet ?: still ?: return@Canvas
        val sprite = if (sheet != null) motion else null
        val w = sprite?.width ?: picture.width
        val h = sprite?.height ?: picture.height
        val origin = if (sprite != null) IntOffset(frame.intValue % sprite.columns * w,
            frame.intValue / sprite.columns * h) else IntOffset.Zero
        if (origin.x + w > picture.width || origin.y + h > picture.height) return@Canvas
        val scale = maxOf(size.width / w, size.height / h)
        val dest = IntSize((w * scale).roundToInt(), (h * scale).roundToInt())
        clipRect {
            drawImage(picture, srcOffset = origin, srcSize = IntSize(w, h),
                dstOffset = IntOffset((size.width.toInt() - dest.width) / 2, (size.height.toInt() - dest.height) / 2),
                dstSize = dest, alpha = alpha)
        }
    }
}
