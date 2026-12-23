package com.chaozj.rble

import android.graphics.Bitmap
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlin.math.roundToInt
import kotlinx.coroutines.CompletableDeferred

/** One oriented, bounded decode for the preview and the final square crop. */
internal class AvatarCrop(bitmap: Bitmap) {
    val image = bitmap.asImageBitmap()
    val result = CompletableDeferred<IntRect>()
}

@Composable
internal fun AvatarCropDialog(pending: AvatarCrop) {
    val image = pending.image
    val start = Offset(image.width / 2f, image.height / 2f)
    val edge = minOf(image.width, image.height).toFloat()
    var center by remember { mutableStateOf(start) }
    var zoom by remember { mutableFloatStateOf(1f) }

    fun adjust(factor: Float, focus: Offset = Offset.Zero, pan: Offset = Offset.Zero) {
        val next = factor.coerceIn(1f, 6f)
        val side = edge / next
        // Keep the source point under the fingers fixed, even near an edge.
        val moved = center + focus * (edge / zoom - side) - pan * side
        val half = side / 2f
        center = Offset(moved.x.coerceIn(half, image.width - half), moved.y.coerceIn(half, image.height - half))
        zoom = next
    }
    fun area(): IntRect {
        val side = (edge / zoom).roundToInt().coerceAtLeast(1)
        val x = (center.x - side / 2f).roundToInt().coerceIn(0, image.width - side)
        val y = (center.y - side / 2f).roundToInt().coerceIn(0, image.height - side)
        return IntRect(x, y, x + side, y + side)
    }
    val cancel = { if (MediaFiles.crop === pending) MediaFiles.cancel() }
    Dialog(onDismissRequest = cancel, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.padding(14.dp).widthIn(max = 384.dp), shape = RoundedCornerShape(22.dp)) {
            Column(Modifier.padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    TextButton(onClick = cancel) { Text("取消") }
                    Spacer(Modifier.weight(1f))
                    Text(if (MediaFiles.picture == PictureUse.Channel) "裁切频道图标" else "裁切头像",
                        style = MaterialTheme.typography.titleMedium)
                    Spacer(Modifier.weight(1f))
                    TextButton(onClick = { pending.result.complete(area()) }) { Text("使用") }
                }
                Canvas(Modifier.weight(1f, fill = false).aspectRatio(1f)
                    .semantics { contentDescription = "拖动图片调整位置，双指缩放" }
                    .pointerInput(image) {
                        detectTransformGestures { point, delta, scale, _ ->
                            val span = size.width.toFloat()
                            adjust(zoom * scale, point / span - Offset(.5f, .5f), delta / span)
                        }
                    }) {
                    val rect = area()
                    val span = size.width.roundToInt()
                    drawImage(image, srcOffset = rect.topLeft, srcSize = rect.size,
                        dstSize = IntSize(span, span), filterQuality = FilterQuality.Medium)
                    val radius = size.minDimension / 2f
                    val mask = Path().apply {
                        fillType = PathFillType.EvenOdd
                        addRect(Rect(Offset.Zero, size))
                        addOval(Rect(this@Canvas.center, radius))
                    }
                    drawPath(mask, Color.Black.copy(alpha = .47f))
                    drawCircle(Color.White, radius, style = Stroke(1.dp.toPx()))
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Slider(zoom, { adjust(it) }, Modifier.weight(1f).semantics { contentDescription = "缩放" },
                        valueRange = 1f..6f)
                    TextButton(onClick = { center = start; zoom = 1f }) { Text("重置") }
                }
            }
        }
    }
}
