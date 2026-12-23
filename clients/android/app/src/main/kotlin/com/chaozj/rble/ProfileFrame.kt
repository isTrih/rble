package com.chaozj.rble

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.AbsoluteAlignment
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import org.json.JSONArray
import org.json.JSONObject

// Physical edges follow the same clockwise order as the nine-slice guides.
internal data class FrameOutsets(
    val top: Int = 0, val right: Int = 0, val bottom: Int = 0, val left: Int = 0,
    val horizontal: Boolean = false, val vertical: Boolean = false,
) {
    val sides get() = listOf(top, right, bottom, left)

    fun link(x: Boolean = horizontal, y: Boolean = vertical) = copy(horizontal = x, vertical = y,
        right = if (x) left else right, bottom = if (y) top else bottom)

    fun move(side: Int, amount: Int): FrameOutsets {
        val value = amount.coerceIn(0, 48)
        return when (side) {
            0 -> copy(top = value, bottom = if (vertical) value else bottom)
            1 -> copy(right = value, left = if (horizontal) value else left)
            2 -> copy(bottom = value, top = if (vertical) value else top)
            else -> copy(left = value, right = if (horizontal) value else right)
        }
    }

    fun put(style: JSONObject): JSONObject = style
        .put("frame_outsets", JSONArray(sides))
        .put("frame_outset", maxOf(top, right, bottom, left))
        .put("frame_links", JSONArray(listOf(horizontal, vertical)))

    companion object {
        val None = FrameOutsets()
        fun read(data: JSONObject?): FrameOutsets {
            val fallback = (data?.optInt("frame_outset", 16) ?: 16).coerceIn(0, 48)
            val values = data?.optJSONArray("frame_outsets")?.takeIf { it.length() == 4 }
            val links = data?.optJSONArray("frame_links")?.takeIf { it.length() == 2 }
            fun side(i: Int) = (values?.optInt(i, fallback) ?: fallback).coerceIn(0, 48)
            return FrameOutsets(side(0), side(1), side(2), side(3))
                .link(links?.optBoolean(0) == true, links?.optBoolean(1) == true)
        }
    }
}

internal fun Modifier.framePadding(frame: FrameOutsets) =
    absolutePadding(frame.left.dp, frame.top.dp, frame.right.dp, frame.bottom.dp)

private val names = listOf("上", "右", "下", "左")

@Composable
internal fun FrameControls(frame: FrameOutsets, update: (FrameOutsets) -> Unit) {
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        FilterChip(frame.horizontal, { update(frame.link(x = !frame.horizontal)) }, label = { Text("左右联动") })
        FilterChip(frame.vertical, { update(frame.link(y = !frame.vertical)) }, label = { Text("上下联动") })
    }
    val values = frame.sides
    for (pair in listOf(listOf(0, 2), listOf(3, 1))) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            for (side in pair) {
                val value = values[side]
                Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceEvenly) {
                    for (step in listOf(-1, 1)) {
                        if (step > 0) Text("${names[side]} $value", maxLines = 1, style = MaterialTheme.typography.labelLarge)
                        IconButton(onClick = { update(frame.move(side, value + step)) }, enabled = value + step in 0..48,
                            modifier = Modifier.size(40.dp).semantics {
                                contentDescription = names[side] + "边" + if (step > 0) "外扩" else "收回"
                            }) { Text(if (step < 0) "−" else "＋") }
                    }
                }
            }
        }
    }
}

@Composable
internal fun BoxScope.FrameHandles(frame: FrameOutsets, update: (FrameOutsets) -> Unit) {
    val density = LocalDensity.current.density
    val current by rememberUpdatedState(frame)
    val change by rememberUpdatedState(update)
    listOf(Alignment.TopCenter, AbsoluteAlignment.CenterRight, Alignment.BottomCenter, AbsoluteAlignment.CenterLeft)
        .forEachIndexed { side, alignment ->
            val horizontal = side % 2 == 1
            var distance by remember { mutableFloatStateOf(0f) }
            val drag = rememberDraggableState { movement ->
                val delta = if (side == 0 || side == 3) -movement else movement
                distance = (distance + delta / density).coerceIn(0f, 48f)
                val next = current.move(side, distance.roundToInt())
                if (next != current) change(next)
            }
            Box(Modifier.align(alignment).size(40.dp)
                .semantics { contentDescription = "拖动调整" + names[side] + "边外扩" }
                .draggable(drag, if (horizontal) Orientation.Horizontal else Orientation.Vertical,
                    startDragImmediately = true, onDragStarted = { distance = current.sides[side].toFloat() }),
                contentAlignment = alignment) {
                Box(Modifier.size(if (horizontal) 10.dp else 32.dp, if (horizontal) 32.dp else 10.dp)
                    .background(colors.primary, CircleShape).border(2.dp, Color.White, CircleShape))
            }
        }
}
