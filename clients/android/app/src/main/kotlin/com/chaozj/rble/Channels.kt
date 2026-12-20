package com.chaozj.rble

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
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
import androidx.compose.ui.graphics.toAndroidRectF
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.text.SimpleDateFormat
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Date
import java.util.Locale
import kotlin.math.roundToInt

internal fun clock(time: Long) = SimpleDateFormat("HH:mm", Locale.getDefault()).format(Date(time))

internal enum class InboxFilter(val label: String) {
    All("全部"), Unread("未读"), Channels("频道"), Direct("私聊"), Voice("语音");

    fun rows(places: List<Place>, query: String): List<Place> {
        val needle = query.trim()
        val result = ArrayList<Place>()
        var heading: Place? = null
        for (place in places) {
            if (place.id == null) {
                if (this == Channels) heading = place
                continue
            }
            val include = when (this) {
                All -> true
                Unread -> place.unread > 0 || place.mentions > 0
                Channels -> !place.direct
                Direct -> place.direct
                Voice -> !place.forum && !place.direct && (place.join || place.people.isNotEmpty())
            }
            if (!include) continue
            if (needle.isNotEmpty() && !place.name.contains(needle, true) && !place.announcement.contains(needle, true)
                && !place.excerpt.contains(needle, true) && place.people.none { it.name.contains(needle, true) }) continue
            heading?.let(result::add)
            heading = null
            result.add(place)
        }
        if (this != Channels) result.sortByDescending { it.latestId }
        return result
    }
}

private val inboxClock = DateTimeFormatter.ofPattern("HH:mm")
private val inboxDate = DateTimeFormatter.ofPattern("M/d")
private fun activityTime(at: Long): String {
    val date = Instant.ofEpochSecond(at).atZone(ZoneId.systemDefault())
    val today = LocalDate.now()
    return when (date.toLocalDate()) {
        today -> date.format(inboxClock)
        today.minusDays(1) -> "昨天"
        else -> date.format(inboxDate)
    }
}

@Composable
private fun LinkBadge(quality: VoiceLink?) {
    if (quality == null || !LocalMemberQuality.current) return
    var detail by remember { mutableStateOf(false) }
    Box {
        Text("${quality.delay} ms", fontSize = 12.sp, fontWeight = FontWeight.SemiBold,
            color = when (quality.grade) {
                "good" -> colors.tertiary
                "fair" -> androidx.compose.ui.graphics.Color(0xFF915500)
                else -> colors.error
            },
            modifier = Modifier.clickable(onClickLabel = "查看语音连接") { detail = true }
                .padding(vertical = 12.dp).semantics { contentDescription = quality.detail })
        DropdownMenu(expanded = detail, onDismissRequest = { detail = false }) {
            Text(quality.detail, Modifier.padding(horizontal = 16.dp, vertical = 8.dp), fontSize = 13.sp)
        }
    }
}

@Composable
internal fun ChannelList(state: CallState, shortcut: (String) -> Unit, chat: () -> Unit) {
    val room = state.room
    var query by remember { mutableStateOf("") }
    var filter by remember { mutableStateOf(InboxFilter.All) }
    val list = remember(state.places, filter, query) { state.places?.let { filter.rows(it, query) } }
    var composing by remember { mutableStateOf(false) }
    if (composing) NewConversation({ composing = false }, chat)
    var selected by remember(room?.channel) { mutableStateOf<Long?>(null) }
    val target = room?.people?.find { it.user == selected && it.user != null }
    if (target != null) {
        val slider = rememberSliderState(value = target.volume.toFloat(), trackRange = 0f..200f)
        AlertDialog(onDismissRequest = { selected = null }, title = {
            Box(Modifier.fillMaxWidth()) {
                decoration(target.worn.profile)?.let { Art(it.base, Modifier.matchParentSize(), 0.12f, cover = true) }
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Monogram(target.display, asset = target.avatar, worn = target.worn)
                    Text(target.display)
                }
            }
        },
            text = {
                Column {
                    Nameplate(target.worn, all = true)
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
    val backdrop = decoration(state.account?.worn?.background)
    if (backdrop != null) {
        Art(backdrop.base, Modifier.fillMaxSize(), 0.13f, cover = true)
    } else if (state.theme.background.isNotBlank()) {
        ThemeArtwork(state.theme.background, Modifier.fillMaxSize(),
            state.theme.motion.takeIf { state.theme.animations }, alpha = 0.13f)
    }
    LazyColumn(Modifier.fillMaxSize().testTag("channel-directory"), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            Row(Modifier.fillMaxWidth().padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                Heading("会话")
                IconButton(onClick = { composing = true }) { Glyph(R.drawable.ic_message_circle_plus, "发起私聊") }
                Spacer(Modifier.weight(1f))
                if (state.inCall) Small(if (room == null) state.phaseText else "语音 · " + room.title, maxLines = 1)
                else FilledTonalButton(onClick = { Calls.join() }, enabled = state.account?.has(0) == true) {
                    Glyph(R.drawable.ic_headphones, size = 18)
                    Spacer(Modifier.width(6.dp))
                    Text("连接语音")
                }
            }
        }
        if (state.theme.splash.isNotBlank()) item {
            Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(16.dp)) {
                ThemeArtwork(state.theme.splash, Modifier.fillMaxWidth().height(112.dp))
            }
        }
        if (state.theme.welcome.isNotBlank()) item {
            Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(16.dp),
                color = colors.primaryContainer, contentColor = colors.onPrimaryContainer) {
                Text(state.theme.welcome, Modifier.padding(horizontal = 16.dp, vertical = 12.dp))
            }
        }
        if (state.theme.iconUpdate) item {
            TextButton(onClick = { shortcut("profile") }) { Text("图标库有新版本，前往「我的」检查更新") }
        }
        if (state.theme.shortcuts.isNotEmpty()) item {
            androidx.compose.foundation.lazy.LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                items(state.theme.shortcuts, key = { it }) { name ->
                    val label = when (name) {
                        "sound" -> "声音设置"
                        "profile" -> "个人资料"
                        "files" -> if (state.media) "服务器文件" else null
                        "administration" -> if (state.account?.manages == true) "管理中心" else null
                        else -> null
                    }
                    if (label != null) AssistChip(onClick = { shortcut(name) }, label = { Text(label) })
                }
            }
        }
        item("inbox-filter") {
            Column {
                OutlinedTextField(value = query, onValueChange = { query = it.take(128) },
                    placeholder = { Text("搜索会话、成员、公告或摘要", maxLines = 1) },
                    singleLine = true, shape = RoundedCornerShape(22.dp),
                    leadingIcon = { Glyph(R.drawable.ic_search, "搜索会话", 18) },
                    trailingIcon = if (query.isNotEmpty()) ({
                        IconButton(onClick = { query = "" }) { Glyph(R.drawable.ic_x, "清除搜索", 18) }
                    }) else null, modifier = Modifier.fillMaxWidth().testTag("inbox-query"))
                androidx.compose.foundation.lazy.LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    items(InboxFilter.entries, key = { it.name }) { choice ->
                        FilterChip(selected = filter == choice, onClick = { filter = choice }, label = { Text(choice.label) })
                    }
                }
            }
        }
        if (list == null) item { LinearProgressIndicator(Modifier.fillMaxWidth()) }
        else if (list.isEmpty()) item {
            Small(when {
                query.isNotBlank() -> "没有匹配的会话"
                filter == InboxFilter.Unread -> "没有未读消息"
                else -> "暂无会话"
            })
            TextButton(onClick = { Native.command("refresh_community") }) { Text("刷新") }
        } else {
            list.forEachIndexed { index, lane ->
                val id = lane.id
                if (id == null) {
                    item("heading$index") { Small(lane.name, Modifier.padding(start = 8.dp, top = 8.dp)) }
                } else {
                    val active = id == room?.channel
                    item(lane.instance) {
                        PlaceRow(lane, active) { topic -> if (Calls.browse(lane.destination?.copy(topic = topic))) chat() }
                    }
                    if (active) {
                        items(room.people, key = { "peer${it.session}" }) { member ->
                            val speaking = member.session in state.speaking
                            val myself = room.session == member.session
                            Row(Modifier.fillMaxWidth().clickable(enabled = !myself && member.user != null) {
                                selected = member.user
                            }.padding(start = 20.dp, end = 16.dp, top = 5.dp, bottom = 5.dp),
                                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                                Monogram(member.display, speaking, asset = member.avatar, worn = member.worn)
                                Column(Modifier.weight(1f)) {
                                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                                        Text(member.display, Modifier.weight(1f, fill = false), fontWeight = FontWeight.Medium,
                                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                                        if (myself) Small("我", maxLines = 1)
                                    }
                                    Nameplate(member.worn)
                                    if (member.location.isNotBlank()) Small(member.location)
                                }
                                LinkBadge(lane.people.firstOrNull { it.id == member.user }?.quality)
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
private fun PlaceRow(lane: Place, active: Boolean, browse: (Long?) -> Unit) {
    val join = lane.join && !lane.forum && !lane.direct && !active
    var info by remember { mutableStateOf(false) }
    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(18.dp),
        color = if (active) colors.primaryContainer else colors.surface) {
        Row(Modifier.fillMaxWidth().combinedClickable(
            onClick = { if (lane.destination != null) browse(null) else info = true },
            onDoubleClick = if (join) ({ Calls.join(lane.id) }) else null,
            onLongClick = { info = true }, onLongClickLabel = "频道详情")
            .padding(start = 14.dp, end = 6.dp, top = 12.dp, bottom = 12.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(11.dp)) {
            Box(Modifier.size(40.dp).background(if (active) colors.surface else colors.surfaceContainer, RoundedCornerShape(13.dp)),
                contentAlignment = Alignment.Center) {
                if (lane.avatar.isNotBlank()) ChannelGlyph(lane.avatar)
                else Glyph(when {
                    lane.direct -> R.drawable.ic_user_round
                    lane.forum -> R.drawable.ic_message_square_text
                    lane.mode == "voice_only" -> R.drawable.ic_headset
                    !lane.browse -> R.drawable.ic_lock_keyhole
                    else -> R.drawable.ic_hash
                }, color = colors.primary)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(lane.name, Modifier.weight(1f), fontWeight = FontWeight.SemiBold,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (lane.latestAt > 0) Text(activityTime(lane.latestAt), maxLines = 1,
                        color = if (lane.unread > 0) colors.primary else colors.onSurfaceVariant,
                        style = MaterialTheme.typography.labelSmall)
                    if (lane.mentions > 0) Badge(Modifier.clickable(onClickLabel = "查看提及") { browse(lane.mentionTopic) }) {
                        Text("@ " + lane.mentions)
                    }
                    if (lane.unread > 0) Badge { Text(if (lane.unread > 99) "99+" else lane.unread.toString()) }
                }
                if (lane.announcement.isNotBlank()) Small("公告 · " + lane.announcement, maxLines = 1)
                if (lane.mode != "voice_only" && lane.destination?.let(MediaFiles::hasDraft) == true) {
                    Text("草稿", color = colors.primary, style = MaterialTheme.typography.labelLarge)
                } else Small(when {
                    lane.mode == "voice_only" -> "纯语音"
                    !lane.browse -> "仅限频道内成员"
                    lane.latest.isNotBlank() -> lane.excerpt
                    lane.forum -> "文字论坛"
                    else -> lane.description.ifBlank { "暂无消息" }
                }, maxLines = 1)
                if (!active && lane.people.isNotEmpty()) {
                    Small(lane.people.size.toString() + " 人通话 · " + lane.people.joinToString("、", limit = 4) { it.name }, maxLines = 1)
                }
            }
            when {
                active -> IconButton(onClick = { info = true }) { Glyph(R.drawable.ic_audio_lines, "通话中", color = colors.tertiary) }
                join -> IconButton(onClick = { Calls.join(lane.id) }) {
                    Glyph(R.drawable.ic_headphones, "加入语音 " + lane.name, color = colors.primary)
                }
                lane.direct -> Glyph(R.drawable.ic_chevron_right, size = 18, color = colors.onSurfaceVariant)
                else -> IconButton(onClick = { info = true }) { Glyph(R.drawable.ic_info, "频道详情", color = colors.onSurfaceVariant) }
            }
        }
    }
    if (info) AlertDialog(onDismissRequest = { info = false }, title = { Text(lane.name) }, text = {
        LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (lane.announcement.isNotEmpty()) item { Text(lane.announcement) }
            if (lane.description.isNotEmpty()) item { Text(lane.description) }
            if (!lane.forum && !lane.direct) item { Small(lane.people.size.toString() + " 人正在通话") }
            items(lane.people, key = { it.id }) { person ->
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text(person.name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    LinkBadge(person.quality)
                }
            }
        }
    }, dismissButton = { TextButton(onClick = { info = false }) { Text("关闭") } }, confirmButton = {
        if (join) TextButton(onClick = { Calls.join(lane.id); info = false }) { Text("加入语音") }
    })
}

@Composable
internal fun OutputMenu(state: CallState, compact: Boolean = false) {
    val route = state.route
    var expanded by remember { mutableStateOf(false) }
    val title = route.actual?.name ?: "未启用"
    Box {
        TextButton(
            onClick = { expanded = true },
            enabled = route.choices.isNotEmpty() && route.pending == null,
            modifier = Modifier.testTag(if (compact) "call-output" else "settings-output"),
            contentPadding = PaddingValues(horizontal = if (compact) 5.dp else 16.dp),
        ) {
            if (!compact) {
                Glyph(R.drawable.ic_headphones, size = 20)
                Spacer(Modifier.width(12.dp))
                Text("通话输出", Modifier.weight(1f), color = colors.onSurface)
            }
            Text(title, maxLines = 1, fontSize = 14.sp)
            Spacer(Modifier.width(3.dp))
            if (route.pending != null) CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp)
            else Glyph(R.drawable.ic_chevron_right, size = 14)
        }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            route.choices.forEach { device ->
                DropdownMenuItem(text = { Text(device.name) }, trailingIcon = {
                    if (route.actual == device) Glyph(R.drawable.ic_check, "当前输出", color = colors.primary)
                }, onClick = {
                    expanded = false
                    Calls.service?.routing?.select(device.id)
                })
            }
        }
    }
}

@Composable
internal fun VoiceBar(state: CallState, picture: CallPicture, toggleMic: () -> Unit, channels: () -> Unit) {
    DisposableEffect(picture) { onDispose { picture.sourceChanged(null) } }
    val feedback = LocalHapticFeedback.current
    val audio = state.audio
    val room = state.room
    Surface(Modifier.fillMaxWidth(), color = colors.surface) {
        Column(Modifier.padding(horizontal = 12.dp)) {
            HorizontalDivider(color = colors.outlineVariant)
            Row(Modifier.fillMaxWidth().padding(vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f).clickable(onClick = channels).padding(start = 6.dp)
                    .onGloballyPositioned {
                        val bounds = android.graphics.Rect()
                        it.boundsInWindow().toAndroidRectF().roundOut(bounds)
                        picture.sourceChanged(bounds.takeUnless { r -> r.isEmpty })
                    }) {
                    Text(room?.title ?: state.phaseText, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.SemiBold)
                    if (room != null) Small("${room.people.size} 人 · ${clock(state.joinedAt)} 加入 · ${state.phaseText}")
                }
                OutputMenu(state, compact = true)
                FilledTonalIconButton(onClick = toggleMic) {
                    Glyph(if (audio.muted) R.drawable.ic_mic_off else R.drawable.ic_mic,
                        if (audio.muted) "打开麦克风" else "关闭麦克风")
                }
                FilledTonalIconButton(onClick = { Calls.audio(audio.copy(deaf = !audio.deaf)) }) {
                    Glyph(if (audio.deaf) R.drawable.ic_volume_x else R.drawable.ic_volume_2,
                        if (audio.deaf) "打开声音" else "关闭声音")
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
                            feedback.performHapticFeedback(HapticFeedbackType.LongPress)
                            try { tryAwaitRelease() } finally { pressed = false; Calls.ptt(false) }
                        })
                    }, contentAlignment = Alignment.Center) {
                    Text(if (pressed) "松开结束" else "按住说话", color = if (pressed) colors.onTertiaryContainer else colors.onPrimaryContainer)
                }
            }
        }
    }
}
