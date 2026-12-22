package com.chaozj.rble

import androidx.compose.foundation.background
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.InputTransformation
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.maxLengthTrim
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.text.input.ImeAction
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
import androidx.compose.ui.draw.clip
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
    All("消息"), Unread("未读"), Voice("语音");

    fun rows(places: List<Place>, query: String): List<Place> {
        val needle = query.trim()
        val result = ArrayList<Place>()
        var heading: Place? = null
        for (place in places) {
            if (place.id == null) {
                if (this == All) heading = place
                continue
            }
            val include = when (this) {
                All -> true
                Unread -> place.unread > 0 || place.mentions > 0
                Voice -> !place.forum && !place.direct && (place.join || place.people.isNotEmpty())
            }
            if (!include) continue
            if (needle.isNotEmpty() && !place.name.contains(needle, true) && !place.announcement.contains(needle, true)
                && !place.excerpt.contains(needle, true) && place.people.none { it.name.contains(needle, true) }) continue
            heading?.let(result::add)
            heading = null
            result.add(place)
        }
        if (this != All) result.sortByDescending { it.latestId }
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
    val search = rememberTextFieldState()
    val query = search.text.toString()
    var filter by rememberSaveable { mutableStateOf(InboxFilter.All) }
    val list = remember(state.places, filter, query) { state.places?.let { filter.rows(it, query) } }
    var composing by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    if (composing) NewConversation(query) { composing = false }
    val backdrop = decoration(state.account?.worn?.background)
    Box(Modifier.fillMaxSize().background(colors.surface)) {
        if (backdrop != null) {
            Art(backdrop.base, Modifier.fillMaxSize(), 0.13f, cover = true)
        } else if (state.theme.background.isNotBlank()) {
            ThemeArtwork(state.theme.background, Modifier.fillMaxSize(),
                state.theme.motion.takeIf { state.theme.animations }, alpha = 0.13f)
        }
        Column {
            Row(Modifier.fillMaxWidth().padding(start = 4.dp, end = 8.dp).heightIn(min = 56.dp),
                verticalAlignment = Alignment.CenterVertically) {
                Box {
                    IconButton(onClick = { menu = true }) {
                        BadgedBox(badge = { if (AppUpdates.label != null || ChannelFiles.busy) Badge() }) {
                            val me = state.account
                            if (me == null) Glyph(R.drawable.ic_menu, "主菜单")
                            else Monogram(me.nickname, size = 34, asset = me.avatar, worn = me.worn, away = me.away)
                        }
                    }
                    DropdownMenu(menu, { menu = false }) {
                        Small(state.host, Modifier.padding(horizontal = 16.dp, vertical = 6.dp), 1)
                        DropdownMenuItem(text = { Text("我的") }, leadingIcon = { Glyph(R.drawable.ic_user_round) },
                            onClick = { menu = false; shortcut("profile") })
                        if (state.media) DropdownMenuItem(text = { Text("服务器文件") }, modifier = Modifier.testTag("server-files"),
                            leadingIcon = { Glyph(R.drawable.ic_folder) }, onClick = { menu = false; shortcut("files") })
                        if (state.account?.manages == true) DropdownMenuItem(text = { Text("管理中心") },
                            leadingIcon = { Glyph(R.drawable.ic_shield_check) }, onClick = { menu = false; shortcut("administration") })
                        DropdownMenuItem(text = { Text("刷新会话") }, leadingIcon = { Glyph(R.drawable.ic_refresh_cw) },
                            onClick = { menu = false; Native.command("refresh_community") })
                    }
                }
                Text(if (state.live) "会话" else "正在连接…", Modifier.weight(1f),
                    fontSize = 20.sp, fontWeight = FontWeight.Bold, maxLines = 1)
                AwayButton(state)
                if (!state.inCall && state.account?.has(0) == true) IconButton(onClick = { Calls.join() }) {
                    Glyph(R.drawable.ic_headphones, "连接语音", color = colors.primary)
                }
            }
            LazyColumn(Modifier.fillMaxSize().testTag("channel-directory"), contentPadding = PaddingValues(bottom = 16.dp)) {
                item("inbox-filter") {
                    val focus = androidx.compose.ui.platform.LocalFocusManager.current
                    Row(Modifier.fillMaxWidth().padding(horizontal = 15.dp).background(colors.surfaceContainer, CircleShape)
                        .heightIn(min = 42.dp).padding(start = 14.dp, end = 6.dp), verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Glyph(R.drawable.ic_search, "搜索会话", 18, colors.onSurfaceVariant)
                        BasicTextField(state = search, inputTransformation = InputTransformation.maxLengthTrim(128),
                            modifier = Modifier.weight(1f).testTag("inbox-query").semantics { contentDescription = "搜索会话、成员或公告" },
                            textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.onSurface), lineLimits = TextFieldLineLimits.SingleLine,
                            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                            onKeyboardAction = { focus.clearFocus() },
                            decorator = { field ->
                                Box(Modifier.heightIn(min = 42.dp), contentAlignment = Alignment.CenterStart) {
                                    if (query.isEmpty()) Text("搜索会话、成员或公告", color = colors.onSurfaceVariant,
                                        fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    field()
                                }
                            })
                        if (query.isNotEmpty()) IconButton(onClick = { search.edit { replace(0, length, "") }; focus.clearFocus() }, modifier = Modifier.size(40.dp)) {
                            Glyph(R.drawable.ic_x, "清除搜索", 18)
                        }
                    }
                    if (query.isNotBlank()) TextButton(onClick = { composing = true; focus.clearFocus() }) {
                        Glyph(R.drawable.ic_user_round)
                        Text("查找社区成员")
                    }
                    Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 2.dp)) {
                        InboxFilter.entries.forEach { choice ->
                            val selected = filter == choice
                            Box(Modifier.weight(1f).heightIn(min = 46.dp)
                                .selectable(selected = selected, role = Role.Tab, onClick = { filter = choice; focus.clearFocus() }),
                                contentAlignment = Alignment.Center) {
                                Text(choice.label, color = if (selected) colors.primary else colors.onSurfaceVariant,
                                    fontWeight = if (selected) FontWeight.Bold else FontWeight.Medium, fontSize = 14.sp, maxLines = 1)
                                if (selected) Box(Modifier.align(Alignment.BottomCenter).size(32.dp, 3.dp).background(colors.primary, CircleShape))
                            }
                        }
                    }
                    HorizontalDivider(color = colors.outlineVariant)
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
                if (list == null) item { LinearProgressIndicator(Modifier.fillMaxWidth()) }
                else if (list.isEmpty()) item {
                    Column(Modifier.fillMaxWidth().padding(28.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Small(when {
                            query.isNotBlank() -> "没有匹配的会话"
                            filter == InboxFilter.Unread -> "没有未读消息"
                            else -> "暂无会话"
                        })
                        TextButton(onClick = { Native.command("refresh_community") }) { Text("刷新") }
                    }
                } else {
                    list.forEachIndexed { index, lane ->
                        if (lane.id == null) {
                            item("heading$index") { Small(lane.name, Modifier.padding(start = 16.dp, top = 10.dp, bottom = 4.dp)) }
                        } else item(lane.instance) {
                            PlaceRow(state, lane) { topic -> if (Calls.browse(lane.destination?.copy(topic = topic))) chat() }
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun ChannelMark(lane: Place, active: Boolean, size: Int = 50) {
    if (lane.direct) {
        Monogram(lane.name, size = size, asset = lane.portrait?.avatar, worn = lane.portrait?.worn ?: Worn(), recipient = lane.peer, away = lane.peerAway)
        return
    }
    Box(Modifier.size(size.dp).background(if (active) colors.tertiaryContainer else colors.primaryContainer, CircleShape),
        contentAlignment = Alignment.Center) {
        if (lane.avatar.isNotBlank()) ChannelGlyph(lane.avatar)
        else Glyph(when {
            !lane.browse -> R.drawable.ic_lock_keyhole
            lane.forum -> R.drawable.ic_message_square_text
            lane.mode == "voice_only" -> R.drawable.ic_headset
            else -> R.drawable.ic_hash
        }, color = if (active) colors.tertiary else colors.primary)
        lane.icon?.let { LocalPicture(PictureKey("channel_icon", it), Modifier.matchParentSize().clip(CircleShape), fill = true) }
        if (active) Box(Modifier.align(Alignment.BottomEnd).size(18.dp).background(colors.tertiary, CircleShape),
            contentAlignment = Alignment.Center) { Glyph(R.drawable.ic_audio_lines, "通话中", 13, colors.onTertiary) }
    }
}

@Composable
private fun PlaceRow(state: CallState, lane: Place, browse: (Long?) -> Unit) {
    val active = state.room?.channel == lane.id
    val join = lane.join && !lane.forum && !lane.direct && !active
    var info by remember { mutableStateOf(false) }
    val open = { if (lane.destination != null && lane.mode != "voice_only") browse(lane.mentionTopic) else info = true }
    Row(Modifier.fillMaxWidth().background(if (lane.peerAway) androidx.compose.ui.graphics.Color(0xfffff5de) else androidx.compose.ui.graphics.Color.Transparent).combinedClickable(
        onClick = open, onDoubleClick = if (join) ({ Calls.join(lane.id) }) else null,
        onLongClick = { info = true }, onLongClickLabel = "频道详情")
        .padding(horizontal = 15.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        if (lane.direct) ChannelMark(lane, active)
        else Box(Modifier.clickable(onClickLabel = "预览频道") { info = true }) { ChannelMark(lane, active) }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(lane.name, Modifier.weight(1f), fontWeight = FontWeight.SemiBold,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (lane.peerAway) AwayTag()
                if (lane.latestAt > 0) Text(activityTime(lane.latestAt), maxLines = 1,
                    color = if (lane.unread > 0) colors.primary else colors.onSurfaceVariant, style = MaterialTheme.typography.labelMedium)
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                if (lane.mode != "voice_only" && lane.destination?.let(MediaFiles::hasDraft) == true) {
                    Text("草稿", color = colors.error, style = MaterialTheme.typography.labelLarge)
                }
                Text(when {
                    !lane.browse -> "仅限频道内成员"
                    lane.latest.isNotBlank() -> lane.excerpt
                    lane.people.isNotEmpty() -> lane.people.joinToString("、", limit = 4) { it.name + if (it.away) "（暂离）" else "" }
                    lane.announcement.isNotBlank() -> lane.announcement
                    lane.mode == "voice_only" -> "纯语音"
                    lane.forum -> "还没有帖子"
                    else -> lane.description.ifBlank { "暂无消息" }
                }, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodyMedium, color = colors.onSurfaceVariant)
                if (lane.people.isNotEmpty() && !lane.direct) {
                    BoxWithConstraints(Modifier.fillMaxWidth(.47f), contentAlignment = Alignment.CenterEnd) {
                        val capacity = ((maxWidth - 28.dp) / 15.dp).toInt().coerceIn(1, 8)
                        val visible = minOf(capacity, lane.people.size)
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                            Row(horizontalArrangement = Arrangement.spacedBy((-6).dp)) {
                                lane.people.take(visible).forEach { person ->
                                    Box(Modifier.background(colors.surface, CircleShape).padding(1.dp)) {
                                        Monogram(person.name, size = 19, asset = person.portrait?.avatar,
                                            worn = person.portrait?.worn ?: Worn(), away = person.away, compact = true)
                                    }
                                }
                            }
                            if (lane.people.size > visible) Text("+${lane.people.size - visible}", color = colors.tertiary,
                                style = MaterialTheme.typography.labelSmall, maxLines = 1)
                        }
                    }
                }
                if (lane.mentions > 0) Text("@${lane.mentions}", color = colors.primary, fontWeight = FontWeight.Bold,
                    style = MaterialTheme.typography.labelLarge)
                if (lane.unread > 0) Badge(containerColor = colors.primary) {
                    Text(if (lane.unread > 99) "99+" else lane.unread.toString())
                }
            }
        }
    }
    HorizontalDivider(Modifier.padding(start = 77.dp), color = colors.outlineVariant.copy(alpha = 0.56f))
    if (info) ChannelDetails(state, lane) { info = false }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ChannelDetails(state: CallState, lane: Place, close: () -> Unit) {
    val room = state.room?.takeIf { it.channel == lane.id }
    var selected by remember(room?.channel) { mutableStateOf<Long?>(null) }
    val target = room?.people?.find { it.user == selected && it.user != null }
    if (target != null) {
        val slider = rememberSliderState(value = target.volume.toFloat(), trackRange = 0f..200f)
        AlertDialog(onDismissRequest = { selected = null }, title = {
            ProfileSurface(target.worn) {
                Row(Modifier.padding(10.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Monogram(target.display, asset = target.avatar, worn = target.worn, recipient = target.user, close = close)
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
    ModalBottomSheet(onDismissRequest = close, containerColor = colors.surface) {
        LazyColumn(Modifier.fillMaxWidth().padding(bottom = 20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            item {
                Row(Modifier.fillMaxWidth().padding(horizontal = 18.dp), horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    ChannelMark(lane, room != null)
                    Text(lane.name, Modifier.weight(1f), fontWeight = FontWeight.SemiBold, fontSize = 19.sp)
                    if (room == null && lane.join && !lane.forum && !lane.direct) {
                        FilledTonalButton(onClick = { close(); Calls.join(lane.id) }) { Text(if (state.inCall) "切换语音" else "加入语音") }
                    }
                }
            }
            if (lane.announcement.isNotEmpty()) item {
                Column(Modifier.padding(horizontal = 18.dp)) { Small("公告"); Text(lane.announcement) }
            }
            if (lane.description.isNotEmpty()) item {
                Column(Modifier.padding(horizontal = 18.dp)) { Small("介绍"); Text(lane.description) }
            }
            if (state.media && lane.browse && !lane.direct) item {
                TextButton(onClick = { close(); ChannelFiles.show(lane.instance) }, modifier = Modifier.padding(horizontal = 8.dp)) {
                    Glyph(R.drawable.ic_folder); Spacer(Modifier.width(9.dp)); Text("频道文件")
                }
            }
            if (!lane.forum && !lane.direct && lane.browse) item {
                HorizontalDivider(color = colors.outlineVariant)
                Small("语音中 · ${room?.people?.size ?: lane.people.size} 人", Modifier.padding(horizontal = 18.dp, vertical = 9.dp))
            }
            if (room != null) {
                items(room.people, key = { "peer${it.session}" }) { member ->
                    val speaking = member.session in state.speaking
                    val myself = room.session == member.session
                    val peer = lane.people.firstOrNull { it.id == member.user }
                    Row(Modifier.fillMaxWidth().clickable(enabled = !myself && member.user != null) {
                        selected = member.user
                    }.padding(start = 20.dp, end = 16.dp, top = 5.dp, bottom = 5.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Monogram(member.display, speaking, asset = peer?.portrait?.avatar ?: member.avatar,
                            worn = peer?.portrait?.worn ?: member.worn, recipient = member.user, close = close)
                        Column(Modifier.weight(1f)) {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                                Text(member.display, Modifier.weight(1f, fill = false), fontWeight = FontWeight.Medium,
                                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                                if (peer?.away == true) AwayTag()
                                DeviceMark(peer?.platform)
                                if (myself) Small("我", maxLines = 1)
                            }
                            Nameplate(member.worn)
                            if (member.location.isNotBlank()) Small(member.location)
                        }
                        if (peer != null && !myself) ParticipantActions(peer, lane.instance)
                        LinkBadge(peer?.quality)
                        if (member.volume != 100) Small("${member.volume}%")
                        when {
                            speaking -> Glyph(R.drawable.ic_audio_lines, "正在说话", 18, colors.tertiary)
                            member.muted -> Glyph(R.drawable.ic_mic_off, "已闭麦", 18, colors.onSurfaceVariant)
                            else -> Glyph(R.drawable.ic_mic, "麦克风开启", 18, colors.onSurfaceVariant)
                        }
                    }
                }
            } else if (lane.browse && !lane.forum && !lane.direct) {
                items(lane.people, key = { it.id }) { person ->
                    Row(Modifier.fillMaxWidth().padding(horizontal = 18.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Monogram(person.name, size = 36, asset = person.portrait?.avatar, worn = person.portrait?.worn ?: Worn(), recipient = person.id, close = close, away = person.away)
                        Text(person.name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        if (person.away) AwayTag()
                        DeviceMark(person.platform)
                        ParticipantActions(person, lane.instance)
                        LinkBadge(person.quality)
                    }
                }
            }
        }
    }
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
    val speaker = room?.people?.firstOrNull { it.session in state.speaking }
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
                    Text(speaker?.display ?: room?.title ?: state.phaseText, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        fontWeight = FontWeight.SemiBold, color = if (speaker == null) colors.onSurface else colors.tertiary)
                    if (room != null) Small(if (speaker != null) "正在说话 · " + room.title
                        else "${room.people.size} 人 · ${clock(state.joinedAt)} 加入", maxLines = 1)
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
