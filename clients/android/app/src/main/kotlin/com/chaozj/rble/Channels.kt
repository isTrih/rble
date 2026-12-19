package com.chaozj.rble

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.math.roundToInt

internal fun clock(time: Long) = SimpleDateFormat("HH:mm", Locale.getDefault()).format(Date(time))

@Composable
internal fun ChannelList(state: CallState, chat: () -> Unit) {
    val room = state.room
    var selected by remember(room?.channel) { mutableStateOf<Long?>(null) }
    val target = room?.people?.find { it.user == selected && it.user != null }
    if (target != null) {
        val slider = rememberSliderState(value = target.volume.toFloat(), trackRange = 0f..200f)
        AlertDialog(onDismissRequest = { selected = null }, title = { Text(target.display) },
            text = {
                Column {
                    Text("播放音量  ${slider.value.roundToInt()}%")
                    Slider(slider, { slider.value = it })
                    TextButton(onClick = { slider.value = 100f }) { Text("恢复默认") }
                }
            },
            confirmButton = { TextButton(onClick = {
                Native.command("level", "member" to target.user, "percent" to slider.value.roundToInt())
                selected = null
            }) { Text("保存") } },
            dismissButton = { TextButton(onClick = { selected = null }) { Text("取消") } })
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        if (room == null) {
            item {
                Pane(Modifier.padding(top = 8.dp)) {
                    Column(Modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(14.dp)) {
                        Monogram(state.account?.nickname.orEmpty(), size = 60, asset = state.account?.avatar)
                        Heading(state.account?.nickname.orEmpty())
                        Button(onClick = { Calls.join() }, modifier = Modifier.fillMaxWidth().height(52.dp),
                            shape = RoundedCornerShape(16.dp), enabled = !state.inCall) {
                            Glyph(R.drawable.ic_headset)
                            Spacer(Modifier.width(8.dp))
                            Text(if (state.inCall) state.phaseText else "连接语音", fontSize = 16.sp)
                        }
                    }
                }
            }
        } else {
            item {
                Row(Modifier.fillMaxWidth().padding(4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Heading("语音频道")
                    Spacer(Modifier.weight(1f))
                    Small("${room.members.size} 人在线")
                }
            }
            room.lanes.forEachIndexed { index, lane ->
                val id = lane.id
                if (id == null) {
                    item("heading$index") {
                        Small(lane.name, Modifier.padding(start = 8.dp, top = 8.dp))
                    }
                } else {
                    val active = id == room.channel
                    val count = room.members.count { it.channel == id }
                    item("lane$id") {
                        Surface(Modifier.fillMaxWidth(), color = if (active) colors.primaryContainer else colors.surface,
                            shape = RoundedCornerShape(18.dp)) {
                            Row(Modifier.fillMaxWidth()
                                .clickable(enabled = lane.canEnter && state.phase == "connected" && (!active || !lane.voiceOnly)) {
                                    if (active) chat() else Calls.join(id)
                                }
                                .padding(start = (16 + 9 * lane.depth.coerceAtMost(5)).dp, end = 14.dp, top = 16.dp, bottom = 16.dp),
                                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                if (lane.avatar.isNotBlank()) Text(lane.avatar, fontFamily = LocalEmojiFont.current, fontSize = 23.sp)
                                else Glyph(if (lane.canEnter) R.drawable.ic_headphones else R.drawable.ic_lock_keyhole,
                                    color = if (active) colors.onPrimaryContainer else colors.onSurfaceVariant)
                                Column(Modifier.weight(1f)) {
                                    Text(lane.name, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    if (lane.voiceOnly) Small("纯语音")
                                    else if (active && !state.chat?.announcement.isNullOrBlank()) Small(state.chat.announcement)
                                }
                                if (count > 0) Text(count.toString(), fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                                if (active && !lane.voiceOnly) Glyph(R.drawable.ic_messages_square, "打开消息")
                                else if (active) Glyph(R.drawable.ic_check, "当前频道")
                                else if (lane.canEnter) Glyph(R.drawable.ic_chevron_right, "进入频道", 17)
                            }
                        }
                    }
                    if (active) {
                        items(room.people, key = { "peer${it.session}" }) { member ->
                            val speaking = member.session in state.speaking
                            val myself = room.session == member.session
                            Row(Modifier.fillMaxWidth().clickable(enabled = !myself && member.user != null) {
                                selected = member.user
                            }.padding(start = 20.dp, end = 16.dp, top = 5.dp, bottom = 5.dp),
                                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                Monogram(member.display, speaking, asset = member.avatar)
                                Column(Modifier.weight(1f)) {
                                    Text(member.display + if (myself) "（我）" else "", fontWeight = FontWeight.Medium,
                                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    val detail = listOf(member.title, member.location).filter(String::isNotBlank).joinToString(" · ")
                                    if (detail.isNotEmpty()) Small(detail)
                                }
                                if (member.volume != 100) Small("${member.volume}%")
                                when {
                                    speaking -> Glyph(R.drawable.ic_audio_lines, "正在说话", color = colors.tertiary)
                                    member.muted -> Glyph(R.drawable.ic_mic_off, "已闭麦", 18, colors.onSurfaceVariant)
                                    else -> Glyph(R.drawable.ic_mic, "麦克风开启", 18, colors.onSurfaceVariant)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun VoiceBar(state: CallState, toggleMic: () -> Unit, channels: () -> Unit) {
    val audio = state.audio
    val room = state.room
    Surface(Modifier.fillMaxWidth(), color = colors.surface) {
        Column(Modifier.padding(horizontal = 12.dp)) {
            HorizontalDivider(color = colors.outlineVariant)
            Row(Modifier.fillMaxWidth().padding(vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f).clickable(onClick = channels).padding(start = 6.dp)) {
                    Text(room?.title ?: state.phaseText, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.SemiBold)
                    if (room != null) Small("${room.people.size} 人 · ${clock(state.joinedAt)} 加入 · ${state.phaseText}")
                }
                FilledTonalIconButton(onClick = toggleMic) {
                    Glyph(if (audio.muted) R.drawable.ic_mic_off else R.drawable.ic_mic,
                        if (audio.muted) "打开麦克风" else "关闭麦克风")
                }
                FilledTonalIconButton(onClick = { Calls.audio(audio.copy(deaf = !audio.deaf)) }) {
                    Glyph(if (audio.deaf) R.drawable.ic_volume_x else R.drawable.ic_volume_2,
                        if (audio.deaf) "打开扬声器" else "关闭扬声器")
                }
                FilledIconButton(onClick = Calls::leave, colors = IconButtonDefaults.filledIconButtonColors(
                    containerColor = colors.errorContainer, contentColor = colors.onErrorContainer)) {
                    Glyph(R.drawable.ic_phone_off, "离开语音")
                }
            }
            if (state.inputFailed || state.outputFailed) {
                TextButton(onClick = { Native.command("reopen_audio") }) {
                    Text(if (state.inputFailed) "麦克风不可用，重试" else "播放设备不可用，重试")
                }
            }
            if (audio.ptt && !audio.muted) {
                var pressed by remember { mutableStateOf(false) }
                Box(Modifier.fillMaxWidth().height(50.dp).background(
                    if (pressed) colors.tertiaryContainer else colors.primaryContainer, RoundedCornerShape(14.dp))
                    .semantics { role = Role.Button }
                    .pointerInput(room?.channel, state.phase) {
                        detectTapGestures(onPress = {
                            if (Calls.current.phase != "connected") return@detectTapGestures
                            pressed = true
                            Calls.ptt(true)
                            try { tryAwaitRelease() } finally { pressed = false; Calls.ptt(false) }
                        })
                    }, contentAlignment = Alignment.Center) {
                    Text(if (pressed) "松开结束" else "按住说话", color = if (pressed) colors.onTertiaryContainer else colors.onPrimaryContainer)
                }
            }
        }
    }
}
