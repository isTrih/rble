package com.chaozj.rble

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
internal fun MemberDialog() {
    if (MemberCards.selected == null) return
    Dialog(onDismissRequest = MemberCards::dismiss) {
        Surface(shape = RoundedCornerShape(24.dp)) {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("成员资料", Modifier.weight(1f).padding(start = 6.dp), fontWeight = FontWeight.SemiBold)
                    IconButton(onClick = MemberCards::dismiss) { Glyph(R.drawable.ic_x, "关闭") }
                }
                val card = MemberCards.card
                if (card != null) {
                    ProfileSurface(card.worn) {
                        Column(Modifier.padding(18.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                Monogram(card.name, size = 54, asset = card.avatar, worn = card.worn)
                                Column(Modifier.weight(1f)) {
                                    Text(card.name, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold,
                                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    Row(horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment = Alignment.CenterVertically) {
                                        Text("Lv.${card.level}")
                                        if (card.away) AwayTag()
                                    }
                                }
                            }
                            Nameplate(card.worn, all = true)
                            if (card.version.isNotBlank()) Row(verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                DeviceMark(card.platform, LocalContentColor.current)
                                Text(card.version)
                            }
                            if (card.location.isNotBlank()) Text(card.location)
                        }
                    }
                    if (card.id != Calls.current.account?.id) {
                        Button(onClick = MemberCards::chat, enabled = !Recipients.pending, modifier = Modifier.fillMaxWidth()) {
                            Text("私聊")
                        }
                    }
                } else if (MemberCards.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
                else {
                    Text("暂时无法查看该成员")
                    TextButton(onClick = MemberCards::retry) { Text("重试") }
                }
            }
        }
    }
}

@Composable
internal fun ProfileSurface(worn: Worn, content: @Composable () -> Unit) {
    val art = decoration(worn.profile)
    Surface(shape = RoundedCornerShape(18.dp), color = colors.surfaceContainerLow,
        contentColor = if (art != null) worn.profileInk ?: colors.onSurface else colors.onSurface) {
        Box(Modifier.fillMaxWidth()) {
            if (art != null) Art(art.base, Modifier.matchParentSize(), cover = true)
            content()
        }
    }
}
