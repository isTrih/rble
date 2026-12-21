package com.chaozj.rble

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.dp
import kotlin.math.abs

@Composable
internal fun PhotoControls(index: Int, count: Int, modifier: Modifier, enabled: Boolean = true, select: (Int) -> Unit) {
    Row(modifier.height(48.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(enabled = enabled, onClick = { select((index + count - 1) % count) }) {
            Glyph(R.drawable.ic_chevron_left, "上一张", 18, LocalContentColor.current)
        }
        Text("${index + 1} / $count", style = MaterialTheme.typography.labelMedium, maxLines = 1)
        IconButton(enabled = enabled, onClick = { select((index + 1) % count) }) {
            Glyph(R.drawable.ic_chevron_right, "下一张", 18, LocalContentColor.current)
        }
    }
}

@Composable
private fun PhotoCard(file: Attachment, modifier: Modifier, framed: Boolean = false) {
    val shape = RoundedCornerShape(14.dp)
    Box(modifier.clip(shape).background(colors.surfaceContainerLow)
        .then(if (framed) Modifier.border(1.5.dp, Color.White, shape) else Modifier),
        contentAlignment = Alignment.Center) {
        Glyph(R.drawable.ic_image, size = 23, color = colors.primary)
        file.picture?.let { LocalPicture(it, Modifier.fillMaxSize(), fill = true) }
    }
}

@Composable
internal fun PhotoAlbum(photos: List<Attachment>) {
    if (photos.size == 2) {
        Row(Modifier.widthIn(max = 290.dp).aspectRatio(2.04f), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            photos.forEachIndexed { i, file ->
                key(file) {
                    PhotoCard(file, Modifier.weight(1f).fillMaxHeight()
                        .clickable(onClickLabel = "打开图片 ${i + 1} / 2") { MediaFiles.open(file, photos) })
                }
            }
        }
        return
    }
    var index by remember(photos) { mutableIntStateOf(0) }
    var drag by remember(photos) { mutableFloatStateOf(0f) }
    val count = photos.size
    // Fixed outer bounds, three decoded previews at most. Leave vertical
    // gestures to the conversation and open an original only on a tap.
    Box(Modifier.widthIn(max = 246.dp).aspectRatio(1.22f), contentAlignment = Alignment.Center) {
        Box(Modifier.fillMaxSize().clickable(onClickLabel = "打开图片 ${index + 1} / $count") {
            MediaFiles.open(photos[index], photos)
        }.pointerInput(photos) {
            detectHorizontalDragGestures(
                onDragStart = { drag = 0f },
                onDragEnd = {
                    if (abs(drag) > 26.dp.toPx()) index = (index + count + if (drag < 0f) 1 else -1) % count
                    drag = 0f
                },
                onDragCancel = { drag = 0f },
            ) { _, delta -> drag += delta }
        }, contentAlignment = Alignment.Center) {
            for (layer in 2 downTo 0) {
                val photo = photos[(index + layer) % count]
                key(photo) {
                    PhotoCard(photo, Modifier.fillMaxWidth(.80f).fillMaxHeight(.85f).graphicsLayer {
                        val shift = (drag * .45f).coerceIn(-20.dp.toPx(), 20.dp.toPx())
                        translationX = when (layer) { 1 -> -size.width * .068f; 2 -> size.width * .068f; else -> shift }
                        translationY = size.height * if (layer == 0) .056f else -.018f
                        rotationZ = when (layer) { 1 -> -6f; 2 -> 6f; else -> shift / 12.dp.toPx() }
                        shadowElevation = 3.dp.toPx()
                        shape = RoundedCornerShape(14.dp)
                    }, framed = true)
                }
            }
        }
        Box(Modifier.align(Alignment.BottomCenter).padding(bottom = 4.dp), contentAlignment = Alignment.Center) {
            Box(Modifier.matchParentSize().padding(vertical = 7.dp).background(Color.Black.copy(alpha = .58f), RoundedCornerShape(18.dp)))
            CompositionLocalProvider(LocalContentColor provides Color.White) {
                PhotoControls(index, count, Modifier) { index = it }
            }
        }
    }
}
