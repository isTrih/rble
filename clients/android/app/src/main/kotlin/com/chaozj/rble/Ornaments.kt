package com.chaozj.rble

import android.animation.ValueAnimator
import androidx.compose.foundation.background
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
    val title: Emblem? = null, val badges: List<Emblem> = emptyList(),
    val bubble: DecorationKey? = null, val profile: DecorationKey? = null, val background: DecorationKey? = null,
)
internal fun JSONObject.equipment(): Worn {
    val data = optJSONObject("equipment") ?: return Worn()
    fun one(name: String) = data.optJSONArray(name)?.optJSONObject(0)?.decorationKey()
    fun named(name: String) = data.rows(name) {
        Emblem(it.decorationKey(), it.text("label").trim(), it.text("color").titleInk())
    }.filter { it.label.isNotEmpty() && it.label.length <= 128 && it.label.none(Char::isISOControl) }
    return Worn(one("avatar"), one("avatar_frame"), named("title").firstOrNull(),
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
    insets: List<Int> = emptyList()) {
    ThemeArtwork(art.path, modifier.graphicsLayer {
        scaleX = art.scale
        scaleY = art.scale
        translationX = art.dx * size.width
        translationY = art.dy * size.height
    }, art.motion.takeIf { LocalAnimations.current }, alpha * art.opacity, art.looping, cover,
        insets, art.width, art.height)
}

@Composable
internal fun Nameplate(worn: Worn, all: Boolean = false, compact: Boolean = false) {
    if (worn.title == null && worn.badges.isEmpty()) return
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalArrangement = Arrangement.spacedBy(3.dp),
            itemVerticalAlignment = Alignment.CenterVertically) {
            worn.title?.let { title ->
                val plate = decoration(title.key)
                val gradient = plate?.gradient.orEmpty().map { it.copy(alpha = 0.11f) }
                val ink = plate?.ink ?: title.color ?: Color(0xFF383B8C)
                val surface = when {
                    title.key != null || ink.luminance() <= 0.13f -> Color(0xFFEDEEFE)
                    ink.luminance() >= 0.18f -> Color.Black
                    else -> Color.White
                }
                Box(Modifier.widthIn(max = if (all) 240.dp else if (compact) 80.dp else 148.dp).clip(RoundedCornerShape(5.dp)).background(surface)) {
                    if (gradient.size > 1) Box(Modifier.matchParentSize().background(Brush.horizontalGradient(gradient)))
                    if (plate != null) Art(plate.base, Modifier.matchParentSize(), 0.12f)
                    Text(title.label, Modifier.padding(horizontal = 6.dp, vertical = 2.dp), maxLines = 1,
                        overflow = TextOverflow.Ellipsis, color = ink,
                        style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold)
                }
            }
            if (!all && worn.badges.isNotEmpty()) {
                if (compact && worn.title != null) {
                    val first = worn.badges.first()
                    val icon = decoration(first.key)
                    if (icon != null) Art(icon.base, Modifier.size(16.dp))
                    else Glyph(R.drawable.ic_badge_check, first.label, 16, colors.tertiary)
                } else BadgeLabel(worn.badges.first(), worn.badges.size - 1)
            }
        }
        if (all) worn.badges.forEach { BadgeLabel(it, 0) }
    }
}

@Composable
private fun BadgeLabel(badge: Emblem, more: Int) {
    val image = decoration(badge.key)
    Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
        if (image != null) Art(image.base, Modifier.size(16.dp))
        else Glyph(R.drawable.ic_badge_check, size = 16, color = colors.tertiary)
        Text(badge.label, Modifier.weight(1f, fill = false), color = colors.tertiary, maxLines = 1,
            overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelMedium)
        if (more > 0) Small("+$more", maxLines = 1)
    }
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
        image?.corner?.let { Art(it, Modifier.align(Alignment.TopEnd).size(18.dp)) }
    }
}
