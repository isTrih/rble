package com.chaozj.rble

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt

// Only an edge changes. Padding and custom style keys are independent.
internal fun List<Int>.withGuide(index: Int, value: Int, width: Int, height: Int): List<Int> {
    val size = if (index % 2 == 0) height else width
    val end = maxOf(0, size - this[(index + 2) % 4] - 1)
    return toMutableList().apply { this[index] = value.coerceIn(0, end) }
}

// Changing to smaller artwork keeps every valid axis intact. Refit only
// an axis whose two caps would consume the entire new image.
internal fun List<Int>.fitGuides(width: Int, height: Int): List<Int> =
    mapIndexed { i, value ->
        val span = if (i % 2 == 0) height else width
        if (value + this[(i + 2) % 4] < span) value else span / 4
    }

@Composable
internal fun SliceEditor(path: String, width: Int, height: Int, edges: List<Int>,
    padding: List<Int> = listOf(8, 12, 8, 12), ink: Color? = null, opacity: Float = 1f,
    edit: (List<Int>) -> Unit) {
    val density = LocalDensity.current
    val latest by rememberUpdatedState(edges)
    val update by rememberUpdatedState(edit)
    var long by remember { mutableStateOf(true) }
    var selected by remember { mutableIntStateOf(-1) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("九宫格气泡", Modifier.weight(1f))
        Small(edges.joinToString(" · ") + " px", maxLines = 1)
    }
    BoxWithConstraints(Modifier.fillMaxWidth().padding(14.dp).height(204.dp), contentAlignment = Alignment.Center) {
        val scale = minOf(maxWidth / width, maxHeight / height)
        val pixels = with(density) { scale.toPx() }.coerceAtLeast(0.001f)
        val w = scale * width
        val h = scale * height
        Box(Modifier.size(w, h).background(colors.primary.copy(alpha = .07f))) {
            ThemeArtwork(path, Modifier.matchParentSize(), cover = false)
            Box(Modifier.absoluteOffset(scale * edges[3], scale * edges[0])
                .size(scale * maxOf(0, width - edges[3] - edges[1]), scale * maxOf(0, height - edges[0] - edges[2]))
                .background(colors.primary.copy(alpha = .13f)))
            // Draw the grips above all four line targets. Either grip remains
            // reachable when two guides are a single source pixel apart.
            repeat(8) { pass ->
                val side = pass % 4
                val grip = pass >= 4
                val horizontal = side % 2 == 0
                val reverse = side == 1 || side == 2
                val inset = scale * edges[side]
                val line = if (reverse) (if (horizontal) h else w) - inset else inset
                val limit = maxOf(0, (if (horizontal) height else width) - edges[(side + 2) % 4] - 1)
                val name = listOf("上边距", "右边距", "下边距", "左边距")[side]
                val ink = if (selected == side) colors.tertiary else colors.primary
                var distance by remember { mutableFloatStateOf(0f) }
                val state = rememberDraggableState { delta ->
                    distance = (distance + (if (reverse) -delta else delta) / pixels).coerceIn(0f, limit.toFloat())
                    val value = distance.roundToInt()
                    if (value != latest[side]) update(latest.withGuide(side, value, width, height))
                }
                val length = if (horizontal) w else h
                val shift = if (grip) length * (if (side < 2) .34f else .66f) - 18.dp else 0.dp
                val extent = if (grip) 36.dp else length
                val label = if (grip) Modifier.clearAndSetSemantics {} else Modifier.testTag("slice-guide-$side")
                    .semantics {
                        contentDescription = name
                        stateDescription = "${edges[side]} 像素"
                        progressBarRangeInfo = ProgressBarRangeInfo(edges[side].toFloat().coerceAtMost(limit.toFloat()), 0f..limit.toFloat())
                        setProgress { next -> update(latest.withGuide(side, next.roundToInt(), width, height)); true }
                    }
                Box(Modifier.absoluteOffset(if (horizontal) shift else line - 12.dp,
                    if (horizontal) line - 12.dp else shift)
                    .requiredSize(if (horizontal) extent else 24.dp, if (horizontal) 24.dp else extent)
                    .then(label)
                    .draggable(state, if (horizontal) Orientation.Vertical else Orientation.Horizontal,
                        startDragImmediately = true,
                        onDragStarted = { distance = latest[side].toFloat(); selected = side },
                        onDragStopped = { selected = -1 }),
                    contentAlignment = Alignment.Center) {
                    if (!grip) Box(Modifier.size(if (horizontal) w else 2.dp, if (horizontal) 2.dp else h).background(ink))
                    else Box(Modifier.size(if (horizontal) 27.dp else 10.dp, if (horizontal) 10.dp else 27.dp)
                        .background(Color.White, CircleShape).border(2.dp, ink, CircleShape))
                }
            }
        }
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("拉伸预览", Modifier.weight(1f))
        TextButton(onClick = { long = !long }) { Text(if (long) "短消息" else "长消息") }
    }
    Box {
        ThemeArtwork(path, Modifier.matchParentSize(), cover = false, alpha = opacity,
            insets = edges, sourceWidth = width, sourceHeight = height)
        Text(if (long) "周末联赛开始报名啦，今晚八点在主频道集合！" else "一起出发吧！",
            Modifier.padding(start = padding[3].dp, top = padding[0].dp, end = padding[1].dp, bottom = padding[2].dp),
            color = ink ?: Color.Unspecified)
    }
}
