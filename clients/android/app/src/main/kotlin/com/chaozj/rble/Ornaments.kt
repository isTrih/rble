package com.chaozj.rble

import android.animation.ValueAnimator
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.TextButton
import androidx.compose.ui.unit.Dp
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import org.json.JSONObject

internal data class DecorationKey(val asset: Long, val revision: Long, val motion: Boolean = false) {
    fun json() = obj("asset_id" to asset, "revision" to revision, "motion" to motion)
}
internal fun JSONObject.decorationKey(): DecorationKey? {
    if (optBoolean("text_only") || (has("asset") && isNull("asset"))) return null
    val asset = number("asset_id") ?: return null
    val revision = number("revision") ?: return null
    return if (asset > 0 && revision >= 0) DecorationKey(asset, revision, optBoolean("motion")) else null
}
internal fun String.titleInk(): Color? {
    if (length !in listOf(7, 9) || !startsWith('#')) return null
    return substring(1, 7).toIntOrNull(16)?.let { Color(0xFF000000.toInt() or it) }
}

internal data class Emblem(val key: DecorationKey?, val label: String, val color: Color? = null)
internal data class Worn(
    val avatar: DecorationKey? = null, val frame: DecorationKey? = null,
    val titles: List<Emblem> = emptyList(), val badges: List<Emblem> = emptyList(),
    val bubble: DecorationKey? = null, val profile: DecorationKey? = null, val background: DecorationKey? = null,
)
internal fun JSONObject.equipment(): Worn {
    val data = optJSONObject("equipment") ?: return Worn()
    fun one(name: String) = data.optJSONArray(name)?.optJSONObject(0)?.decorationKey()
    fun named(name: String) = data.rows(name) {
        Emblem(it.decorationKey(), it.text("label").trim(), it.text("color").titleInk())
    }.filter { it.label.isNotEmpty() && it.label.length <= 128 && it.label.none(Char::isISOControl) }
    return Worn(one("avatar"), one("avatar_frame"), named("title").take(16),
        named("badge").take(16), one("chat_bubble"), one("profile_background"), one("ui_background"))
}
internal fun JSONObject.motion() = optJSONObject("motion")?.let { sheet ->
    ThemeMotion(sheet.text("path"), sheet.getInt("width"), sheet.getInt("height"),
        sheet.getInt("columns"), sheet.ids("delays"))
}
internal data class Artwork(val path: String, val width: Int, val height: Int, val motion: ThemeMotion?,
    val scale: Float, val dx: Float, val dy: Float, val opacity: Float, val looping: Boolean)
private fun JSONObject.artwork() = Artwork(text("path"), getInt("width"), getInt("height"), motion(),
    getDouble("scale").toFloat(), getDouble("dx").toFloat(), getDouble("dy").toFloat(),
    getDouble("opacity").toFloat(), getBoolean("looping"))
internal data class Decoration(
    val base: Artwork, val layers: List<Artwork>, val corner: Artwork?, val canAnimate: Boolean,
    val insets: List<Int>, val padding: List<Int>, val ink: Color?, val link: Color?, val gradient: List<Color>,
)
private fun rgb(n: Long) = Color(n.toInt() or 0xff000000.toInt())
internal fun JSONObject.decoration() = Decoration(
    getJSONObject("base").artwork(), rows("layers") { it.artwork() }, optJSONObject("corner")?.artwork(),
    getBoolean("can_animate"), ids("insets").map(Long::toInt), ids("padding").map { it.toInt().coerceIn(0, 32) },
    number("text_color")?.let(::rgb), number("link_color")?.let(::rgb), ids("gradient").map(::rgb),
)

internal val LocalAnimations = compositionLocalOf { false }

@Composable
internal fun decoration(ref: DecorationKey?): Decoration? {
    if (ref == null || !LocalMediaReady.current) return null
    val phase by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    if (phase < Lifecycle.State.STARTED) return null
    val animate = phase == Lifecycle.State.RESUMED && LocalAnimations.current && ValueAnimator.areAnimatorsEnabled()
    return key(ref) {
        val still by produceState<Decoration?>(null, ref) { value = MediaFiles.decoration(ref) }
        if (animate && still?.canAnimate == true) {
            val moving by produceState<Decoration?>(null, ref) { value = MediaFiles.decoration(ref.copy(motion = true)) }
            moving ?: still
        } else still
    }
}

@Composable
internal fun Art(art: Artwork, modifier: Modifier, alpha: Float = 1f, cover: Boolean = false,
    insets: List<Int> = emptyList(), contain: Boolean = false) {
    ThemeArtwork(art.path, modifier.graphicsLayer {
        scaleX = art.scale
        scaleY = art.scale
        translationX = art.dx * size.width
        translationY = art.dy * size.height
    }, art.motion.takeIf { LocalAnimations.current }, alpha * art.opacity, art.looping, cover,
        insets, art.width, art.height, contain)
}

@Composable
internal fun TitlePlate(title: Emblem, limit: Dp) {
    val plate = decoration(title.key)
    val gradient = plate?.gradient.orEmpty().map { it.copy(alpha = 0.11f) }
    val ink = plate?.ink ?: title.color ?: Color(0xFF383B8C)
    val surface = when {
        title.key != null || ink.luminance() <= 0.13f -> Color(0xFFEDEEFE)
        ink.luminance() >= 0.18f -> Color.Black
        else -> Color.White
    }
    Box(Modifier.widthIn(max = limit).clip(RoundedCornerShape(5.dp)).background(surface)) {
        if (gradient.size > 1) Box(Modifier.matchParentSize().background(Brush.horizontalGradient(gradient)))
        if (plate != null) Art(plate.base, Modifier.matchParentSize(), 0.12f)
        Text(title.label, Modifier.padding(horizontal = 6.dp, vertical = 2.dp), maxLines = 1,
            overflow = TextOverflow.Ellipsis, color = ink,
            style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun BadgeImage(badge: Emblem, height: Dp, width: Dp) {
    val image = decoration(badge.key)
    if (image != null) {
        val aspect = image.base.width.toFloat() / image.base.height.coerceAtLeast(1)
        val span = minOf(height * aspect, width)
        Box(Modifier.size(span, minOf(height, span / aspect))) {
            Art(image.base, Modifier.matchParentSize(), contain = true)
            image.layers.forEach { Art(it, Modifier.matchParentSize(), contain = true) }
        }
    } else Glyph(R.drawable.ic_badge_check, badge.label, minOf(height, width).value.toInt(), colors.tertiary)
}

@Composable
internal fun BadgeLine(badges: List<Emblem>, limit: Dp, expand: () -> Unit) {
    if (badges.isEmpty()) return
    val visible = minOf(6, badges.size, maxOf(1, (limit / 34.dp).toInt()))
    val more = badges.size - visible
    val span = minOf(84.dp, (limit - if (more > 0) 34.dp else 0.dp) / visible - 4.dp).coerceAtLeast(16.dp)
    var selected by remember(badges) { mutableStateOf<Emblem?>(null) }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        badges.take(visible).forEach { badge ->
            Box(Modifier.sizeIn(minWidth = 20.dp, minHeight = 20.dp)
                .clickable(onClickLabel = badge.label) { selected = badge }, contentAlignment = Alignment.Center) {
                BadgeImage(badge, 17.dp, span)
            }
        }
        if (more > 0) Text("+$more", Modifier.clickable(onClick = expand), style = MaterialTheme.typography.labelSmall)
    }
    selected?.let { badge ->
        AlertDialog(onDismissRequest = { selected = null },
            text = {
                Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    BadgeImage(badge, 84.dp, 228.dp)
                    Text(badge.label, fontWeight = FontWeight.SemiBold)
                }
            }, confirmButton = { TextButton(onClick = { selected = null }) { Text("关闭") } })
    }
}

@Composable
internal fun Nameplate(worn: Worn, all: Boolean = false) {
    if (worn.titles.isEmpty() && worn.badges.isEmpty()) return
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (worn.titles.isNotEmpty()) FlowRow(horizontalArrangement = Arrangement.spacedBy(5.dp),
            verticalArrangement = Arrangement.spacedBy(3.dp), itemVerticalAlignment = Alignment.CenterVertically) {
            worn.titles.take(if (all) 16 else 2).forEach { TitlePlate(it, if (all) 240.dp else 92.dp) }
            if (!all && worn.titles.size > 2) Small("+${worn.titles.size - 2}")
        }
        if (all) worn.badges.forEach { badge ->
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                BadgeImage(badge, 30.dp, 108.dp)
                Text(badge.label, Modifier.weight(1f, fill = false), color = colors.tertiary, maxLines = 2,
                    overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelMedium)
            }
        } else if (worn.badges.isNotEmpty()) {
            var detail by remember { mutableStateOf(false) }
            BoxWithConstraints { BadgeLine(worn.badges, maxWidth) { detail = true } }
            if (detail) WardrobeDetails(worn) { detail = false }
        }
    }
}

@Composable
internal fun WardrobeDetails(worn: Worn, close: () -> Unit) {
    AlertDialog(onDismissRequest = close, title = { Text("佩戴中") },
        text = { Column(Modifier.verticalScroll(rememberScrollState())) { Nameplate(worn, all = true) } },
        confirmButton = { TextButton(onClick = close) { Text("关闭") } })
}

@Composable
internal fun Bubble(key: DecorationKey?, mine: Boolean, forum: Boolean, bare: Boolean = false,
    content: @Composable ColumnScope.(Decoration?) -> Unit) {
    if (bare) {
        Column { content(null) }
        return
    }
    val image = decoration(key)?.takeIf { !forum && it.padding.size == 4 }
    val shape = RoundedCornerShape(topStart = 16.dp, topEnd = 16.dp,
        bottomStart = if (mine) 16.dp else 5.dp, bottomEnd = if (mine) 5.dp else 16.dp)
    val surface = if (forum || image != null) Modifier else Modifier.clip(shape)
    val padding = when {
        forum -> PaddingValues(0.dp)
        image != null -> {
            val (top, right, bottom, left) = image.padding
            PaddingValues(start = left.dp, end = right.dp, top = top.dp, bottom = bottom.dp)
        }
        else -> PaddingValues(horizontal = 12.dp, vertical = 8.dp)
    }
    Box(surface.background(colors.surface)) {
        if (image != null) Art(image.base, Modifier.matchParentSize(), 0.19f, insets = image.insets)
        Column(Modifier.padding(padding), verticalArrangement = Arrangement.spacedBy(3.dp)) { content(image) }
        image?.corner?.let { corner ->
            val width = minOf(88.dp, 30.dp * (corner.width.toFloat() / corner.height.coerceAtLeast(1)))
            Art(corner, Modifier.align(Alignment.TopEnd).offset(7.dp, (-7).dp).requiredSize(width, 30.dp), contain = true)
        }
    }
}
