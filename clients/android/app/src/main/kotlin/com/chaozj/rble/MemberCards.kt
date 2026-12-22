package com.chaozj.rble

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.window.DialogProperties
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import org.json.JSONObject

internal class MemberProfile(data: JSONObject) {
    val id = data.getLong("id")
    val name = data.text("nickname")
    val away = data.optBoolean("away")
    val level = data.getInt("level")
    val worn = data.equipment()
    val avatar = data.number("avatar_asset_id")
    val cover = data.number("cover_asset_id")
    val location = data.optJSONObject("location")?.text("label").orEmpty()
    val version = data.text("client_version")
    val platform = when (val short = version.substringBefore('-')) {
        "win" -> "windows"
        "mac" -> "macos"
        "watch" -> "watchos"
        else -> short
    }
}

/** Keep profile reads independent of the mention picker and direct-message creation. */
internal object MemberCards {
    private var request = 0
    private var onOpen: (() -> Unit)? = null
    var selected by mutableStateOf<Long?>(null)
        private set
    var card by mutableStateOf<MemberProfile?>(null)
        private set
    var loading by mutableStateOf(false)
        private set

    fun dismiss() {
        selected = null
        onOpen = null
        card = null
        loading = false
    }
    fun show(id: Long, close: (() -> Unit)? = null) {
        if (id <= 0 || Calls.current.account == null) return
        selected = id
        onOpen = close
        retry()
    }
    fun retry() {
        val id = selected ?: return
        request = if (request == Int.MAX_VALUE) 1 else request + 1
        card = null
        loading = Native.command("member_card", "request" to request, "member" to id)
    }
    fun receive(sequence: Int, result: MemberProfile?) {
        if (request != sequence || !loading || selected == null) return
        loading = false
        card = result?.takeIf { it.id == selected }
    }
    fun chat() {
        val id = card?.id ?: return
        val close = onOpen
        dismiss()
        close?.invoke()
        Recipients.direct(id)
    }
}

private val amber = Color(0xffffedbe)
private val brown = Color(0xff854609)

@Composable
internal fun AwayTag() {
    Text("暂离", Modifier.background(amber, RoundedCornerShape(6.dp)).padding(horizontal = 6.dp, vertical = 2.dp),
        color = brown, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold, maxLines = 1)
}

@Composable
internal fun AwayButton(state: CallState) {
    val away = state.account?.away == true
    Button(onClick = Calls::toggleAway, enabled = !state.changingStatus,
        colors = ButtonDefaults.buttonColors(containerColor = if (away) Color(0xff087b5e) else amber,
            contentColor = if (away) Color.White else brown),
        contentPadding = PaddingValues(horizontal = 17.dp, vertical = 6.dp)) {
        Text(if (away) "我回来了" else "暂离", fontWeight = FontWeight.Bold, maxLines = 1)
    }
}

@Composable
internal fun ProfileBanner(id: Long?) {
    val cover = decoration(id?.let { DecorationKey(it, 0) })
    Box(Modifier.fillMaxWidth().aspectRatio(2.5f)) {
        if (cover != null) Art(cover.base, Modifier.matchParentSize(), cover = true)
        else Image(painterResource(R.drawable.profile_hills), null, Modifier.matchParentSize(), contentScale = ContentScale.Crop)
    }
}

@Composable
private fun AllBadges(badges: List<Emblem>, back: () -> Unit) {
    Column(Modifier.padding(12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = back) { Glyph(R.drawable.ic_arrow_left, "返回资料卡") }
            Text("全部徽章 · ${badges.size}", fontWeight = FontWeight.SemiBold)
        }
        Column(Modifier.heightIn(max = 322.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            badges.chunked(2).forEach { row ->
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    row.forEach { badge ->
                        Column(Modifier.weight(1f).background(colors.surfaceContainerLow, RoundedCornerShape(12.dp)).padding(8.dp),
                            horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Box(Modifier.height(56.dp), contentAlignment = Alignment.Center) { BadgeImage(badge, 56.dp, 110.dp) }
                            Text(badge.label, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelMedium)
                        }
                    }
                    if (row.size == 1) Spacer(Modifier.weight(1f))
                }
            }
        }
    }
}

@Composable
private fun ProfileData(label: String, value: String, platform: String? = null) {
    if (value.isBlank()) return
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(label, Modifier.width(66.dp), style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
        if (platform != null) DeviceMark(platform)
        Text(value, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun ProfileBody(card: MemberProfile, more: () -> Unit) {
    val badges = card.worn.badges
    Column(Modifier.verticalScroll(rememberScrollState())) {
        ProfileBanner(card.cover)
        Column(Modifier.padding(horizontal = 16.dp).padding(bottom = 14.dp),
            verticalArrangement = Arrangement.spacedBy(7.dp)) {
            Row(Modifier.fillMaxWidth().height(36.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.width(70.dp).offset(y = (-18).dp).requiredSize(70.dp).background(colors.surface, CircleShape),
                    contentAlignment = Alignment.Center) {
                    Monogram(card.name, size = 64, asset = card.avatar, worn = card.worn, away = card.away)
                }
                if (badges.isNotEmpty()) {
                    BoxWithConstraints(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) {
                        val extra = badges.size > 3
                        val span = ((maxWidth - (if (extra) 62.dp else 16.dp)) / minOf(3, badges.size)).coerceAtLeast(14.dp)
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                            badges.take(3).forEach { badge ->
                                Box(Modifier.height(34.dp).clickable(onClickLabel = "查看徽章", onClick = more), contentAlignment = Alignment.Center) {
                                    BadgeImage(badge, 22.dp, span)
                                }
                            }
                            if (extra) Text("+${badges.size - 3} ›", Modifier.background(colors.secondaryContainer, CircleShape)
                                .clickable(onClickLabel = "全部徽章", onClick = more).padding(horizontal = 7.dp, vertical = 4.dp),
                                style = MaterialTheme.typography.labelMedium)
                        }
                    }
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                val ink = card.worn.profileInk ?: colors.onSurface
                val contrast = if (ink.luminance() > .52f) Modifier.background(Color(0xff27324c), RoundedCornerShape(7.dp))
                    .padding(horizontal = 5.dp) else Modifier
                Text(card.name, Modifier.weight(1f, fill = false).then(contrast), color = ink,
                    style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                if (card.away) AwayTag()
            }
            if (card.worn.titles.isNotEmpty()) Row(Modifier.horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(3.dp)) { card.worn.titles.forEach { TitlePlate(it, 130.dp) } }
            if (card.id != Calls.current.account?.id) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilledTonalButton(onClick = MemberCards::chat, modifier = Modifier.weight(1f), enabled = !Recipients.pending) {
                        Glyph(R.drawable.ic_message_square_text, size = 17)
                        Text("  消息")
                    }
                    MediaFiles.editor.mention?.let { insert ->
                        FilledTonalButton(onClick = { MemberCards.dismiss(); insert(card.id, card.name) },
                            modifier = Modifier.weight(1f)) {
                            Glyph(R.drawable.ic_at_sign, size = 17)
                            Text("  提及")
                        }
                    }
                }
            }
            ProfileData("成员等级", "Lv.${card.level}")
            ProfileData("归属地", card.location)
            ProfileData("客户端", card.version, card.platform)
        }
    }
}

@Composable
internal fun MemberDialog() {
    val id = MemberCards.selected ?: return
    var all by remember(id) { mutableStateOf(false) }
    Dialog(onDismissRequest = { if (all) all = false else MemberCards.dismiss() },
        properties = DialogProperties(usePlatformDefaultWidth = false)) {
        BackHandler(enabled = all) { all = false }
        val card = MemberCards.card
        val frame = decoration(card?.worn?.profile)
        val outset = frame?.frameOutset ?: 0
        Box(Modifier.padding(10.dp).widthIn(max = (316 + 2 * outset).dp)) {
            Surface(Modifier.padding(outset.dp).fillMaxWidth(), color = colors.surface, shape = RoundedCornerShape(19.dp)) {
                Box {
                    when {
                        card != null && all -> AllBadges(card.worn.badges) { all = false }
                        card != null -> ProfileBody(card) { all = true }
                        MemberCards.loading -> Box(Modifier.fillMaxWidth().height(154.dp), contentAlignment = Alignment.Center) {
                            CircularProgressIndicator(Modifier.size(28.dp))
                        }
                        else -> Column(Modifier.padding(22.dp)) {
                            Text("暂时无法查看该成员")
                            TextButton(onClick = MemberCards::retry) { Text("重试") }
                        }
                    }
                    IconButton(onClick = MemberCards::dismiss, modifier = Modifier.align(Alignment.TopEnd).padding(5.dp)) {
                        Box(Modifier.size(31.dp).background(Color.White.copy(alpha = .94f), CircleShape),
                            contentAlignment = Alignment.Center) { Glyph(R.drawable.ic_x, "关闭", 18, colors.onSurface) }
                    }
                }
            }
            if (frame != null) Art(frame.base, Modifier.matchParentSize(), insets = frame.insets, bubbleScale = 0f,
                regions = frame.regions, frameOutset = outset)
        }
    }
}

@Composable
internal fun ProfileSurface(worn: Worn, content: @Composable () -> Unit) {
    val frame = decoration(worn.profile)
    val outset = frame?.frameOutset ?: 0
    Box(Modifier.fillMaxWidth()) {
        Surface(Modifier.fillMaxWidth().padding(outset.dp), shape = RoundedCornerShape(18.dp),
            color = colors.surfaceContainerLow, content = content)
        if (frame != null) Art(frame.base, Modifier.matchParentSize(), insets = frame.insets, bubbleScale = 0f,
            regions = frame.regions, frameOutset = outset)
    }
}
