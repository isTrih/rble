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
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.Dp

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

internal data class BubbleGuide(val x: Int, val y: Int, val size: Int) {
    fun json() = obj("x" to x, "y" to y, "size" to size)
    fun unit(w: Int, h: Int) = minOf(16f / size, 128f / w, 96f / h)
    fun padding(w: Int, h: Int) = listOf(y, w - x - size, h - y - size, x).map { (it * unit(w, h)).roundToInt() }
    fun moved(dx: Int, dy: Int, resize: Boolean, w: Int, h: Int) = if (resize) {
        copy(size = (size + (dx + dy) / 2).coerceIn(1, minOf(w - x, h - y)))
    } else copy(x = (x + dx).coerceIn(0, w - size), y = (y + dy).coerceIn(0, h - size))

    companion object {
        fun centered(w: Int, h: Int): BubbleGuide {
            val size = maxOf(1, minOf(w, h) * 2 / 5)
            return BubbleGuide((w - size) / 2, (h - size) / 2, size)
        }
        fun read(value: org.json.JSONObject?, w: Int, h: Int) = value?.let {
            BubbleGuide(it.optInt("x", -1), it.optInt("y", -1), it.optInt("size"))
        }?.takeIf { it.size in 1..minOf(w, h) && it.x in 0..w - it.size && it.y in 0..h - it.size }
    }
}

@Composable
private fun TextGuide(box: BubbleGuide, width: Int, height: Int, scale: Dp, pixels: Float,
                      ink: Color?, onChange: (BubbleGuide) -> Unit) {
    val current by rememberUpdatedState(box)
    val update by rememberUpdatedState(onChange)
    val side = scale * box.size
    fun Modifier.drag(resize: Boolean) = pointerInput(width, height, pixels, resize) {
        var initial = current
        var distance = Offset.Zero
        detectDragGestures(onDragStart = { initial = current; distance = Offset.Zero }) { change, delta ->
            change.consume()
            distance += delta
            val next = initial.moved((distance.x / pixels).roundToInt(), (distance.y / pixels).roundToInt(), resize, width, height)
            if (next != current) update(next)
        }
    }
    val guideColor = Color(0xff00796c)
    Box(Modifier.absoluteOffset(scale * box.x, scale * box.y).requiredSize(side)
        .background(guideColor.copy(alpha = .13f)).border(1.dp, guideColor)
        .testTag("bubble-glyph").drag(false), contentAlignment = Alignment.Center) {
        Text("字", color = ink ?: colors.onSurface, maxLines = 1,
            fontSize = with(LocalDensity.current) { (side * .78f).toSp() })
    }
    Box(Modifier.absoluteOffset(scale * (box.x + box.size) - 16.dp, scale * (box.y + box.size) - 16.dp)
        .requiredSize(32.dp).testTag("bubble-size").semantics { contentDescription = "缩放字框" }.drag(true),
        contentAlignment = Alignment.Center) {
        Box(Modifier.size(16.dp).background(guideColor, CircleShape).border(2.dp, Color.White, CircleShape))
    }
}

@Composable
private fun RegionControls(value: FixedRegions, cuts: List<Int>, w: Int, h: Int, change: (FixedRegions) -> Unit) {
    val labels = listOf("左上", "上边", "右上", "左边", "", "右边", "左下", "下边", "右下")
    val indices = listOf(0, 0, 1, 3, -1, 1, 3, 2, 2)
    repeat(3) { row ->
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(5.dp),
            verticalAlignment = Alignment.CenterVertically) {
            repeat(3) { col ->
                val cell = row * 3 + col
                val i = indices[cell]
                if (i < 0) Box(Modifier.weight(1f), contentAlignment = Alignment.Center) { Small("拉伸") }
                else {
                    val corner = cell % 2 == 0
                    val active = if (corner) value.corners[i] else value.edges[i] != null
                    androidx.compose.material3.FilterChip(selected = active, modifier = Modifier.weight(1f),
                        enabled = corner || active || value.fits(cuts, w, h, i),
                        label = { Text(labels[cell] + if (active) " ✓" else "", maxLines = 1) },
                        onClick = {
                            if (corner) change(value.copy(corners = value.corners.toMutableList().apply { this[i] = !active }))
                            else change(value.copy(edges = value.edges.toMutableList().apply { this[i] = if (active) null else 300..700 }))
                        })
                }
            }
        }
    }
}

@Composable
private fun EdgeRange(side: Int, value: FixedRegions, cuts: List<Int>, w: Int, h: Int, scale: Dp,
    change: (FixedRegions) -> Unit) {
    val pair = value.edges[side] ?: return
    val horizontal = side % 2 == 0
    val span = if (horizontal) w - cuts[3] - cuts[1] else h - cuts[0] - cuts[2]
    if (span < 3 || cuts[side] < 1) return
    val start = scale * if (horizontal) cuts[3] else cuts[0]
    val thickness = scale * cuts[side] / 2
    val cross = when (side) { 1 -> scale * w - thickness; 2 -> scale * h - thickness; else -> thickness }
    val orange = Color(0xffe87716)
    val pixels = with(LocalDensity.current) { (scale * span).toPx().coerceAtLeast(1f) }
    fun at(n: Int) = start + scale * span * (n / 1000f)
    fun Modifier.place(along: Dp, across: Dp) =
        if (horizontal) absoluteOffset(along, across) else absoluteOffset(across, along)
    val width = at(pair.last) - at(pair.first)
    Box(Modifier.place(at(pair.first), cross - 2.dp).requiredSize(if (horizontal) width else 4.dp,
        if (horizontal) 4.dp else width).background(orange, CircleShape))
    val latest by rememberUpdatedState(value)
    val update by rememberUpdatedState(change)
    repeat(2) { j ->
        var local by remember { mutableFloatStateOf(0f) }
        val mark = if (j == 0) pair.first else pair.last
        val drag = rememberDraggableState { movement ->
            val range = latest.edges[side] ?: return@rememberDraggableState
            local = (local + 1000 * movement / pixels).coerceIn(if (j == 0) 1f else range.first + 1f,
                if (j == 0) range.last - 1f else 999f)
            val next = if (j == 0) local.roundToInt()..range.last else range.first..local.roundToInt()
            if (next != range) update(latest.copy(edges = latest.edges.toMutableList().apply { this[side] = next }))
        }
        Box(Modifier.place(at(mark) - 13.dp, cross - 13.dp).requiredSize(26.dp)
            .semantics { contentDescription = listOf("上", "右", "下", "左")[side] + "边固定区域" + if (j == 0) "起点" else "终点" }
            .draggable(drag, if (horizontal) Orientation.Horizontal else Orientation.Vertical,
                startDragImmediately = true, onDragStarted = { local = mark.toFloat() }),
            contentAlignment = Alignment.Center) {
            Box(Modifier.size(13.dp).background(orange, CircleShape).border(2.dp, Color.White, CircleShape))
        }
    }
}

@Composable
internal fun SliceEditor(path: String, width: Int, height: Int, edges: List<Int>,
    padding: List<Int> = listOf(8, 12, 8, 12), ink: Color? = null, opacity: Float = 1f,
    guide: BubbleGuide? = null, link: Color? = null, move: (BubbleGuide) -> Unit = {},
    frame: Boolean = false, regions: FixedRegions = FixedRegions(), changeRegions: (FixedRegions) -> Unit = {},
    edit: (List<Int>) -> Unit) {
    val density = LocalDensity.current
    val latest by rememberUpdatedState(edges)
    val update by rememberUpdatedState(edit)
    val reference = guide ?: BubbleGuide.centered(width, height)
    var mine by remember { mutableStateOf(true) }
    var long by remember { mutableStateOf(true) }
    var selected by remember { mutableIntStateOf(-1) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(if (frame) "资料卡边框" else "九宫格气泡", Modifier.weight(1f))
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
                if (!frame && pass == 4) TextGuide(reference, width, height, scale, pixels, ink, move)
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
            repeat(4) { i -> EdgeRange(i, regions, edges, width, height, scale, changeRegions) }
        }
    }
    Small("勾选需要固定的区域，拖动橙点调整边上的固定范围。")
    RegionControls(regions, edges, width, height, changeRegions)
    if (frame) return
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("拖动「字」定位，拖绿点缩放", Modifier.weight(1f))
        TextButton(onClick = { move(BubbleGuide.centered(width, height)) }) {
            Text(if (guide == null) "启用字框" else "重置字框")
        }
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Small(if (mine) "本人视角" else "他人视角")
        Spacer(Modifier.weight(1f))
        TextButton(onClick = { mine = !mine }) { Text(if (mine) "切换到他人" else "切换到本人") }
        TextButton(onClick = { long = !long }) { Text(if (long) "单字" else "长消息") }
    }
    val unit = guide?.unit(width, height) ?: minOf(1f, 128f / maxOf(1, edges[1] + edges[3]), 96f / maxOf(1, edges[0] + edges[2]))
    Box(Modifier.fillMaxWidth(), contentAlignment = if (mine) Alignment.CenterEnd else Alignment.CenterStart) {
        Box(Modifier.bubbleMinimum(edges, unit, regions, width, height)) {
            ThemeArtwork(path, Modifier.matchParentSize().bubbleDirection(mine), cover = false, alpha = opacity,
                insets = edges, sourceWidth = width, sourceHeight = height, bubbleScale = unit, regions = regions)
            Column(Modifier.padding((guide?.padding(width, height) ?: padding).bubblePadding(mine))) {
                Text(if (long) "周末联赛开始报名啦，今晚八点在主频道集合！" else "字", color = ink ?: Color.Unspecified)
                if (long) Text("查看活动详情", color = link ?: colors.primary)
            }
        }
    }
}
