package com.chaozj.rble

import android.content.Intent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.gestures.scrollBy
import androidx.core.net.toUri
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.pointer.PointerIcon
import androidx.compose.ui.input.pointer.pointerHoverIcon
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.layout.onVisibilityChanged
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.UUID
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.collectLatest
import org.json.JSONObject

internal fun safeLink(value: String) = value.length <= 2048 && value.none { it.isISOControl() || it == '\\' } && runCatching {
    val uri = value.toUri()
    uri.scheme in listOf("https", "http") && uri.userInfo == null && !uri.host.isNullOrEmpty()
}.getOrDefault(false)

@Composable
internal fun ChannelGlyph(text: String) {
    val face = LocalEmojiFont.current
    Text(remember(text, face) { buildAnnotatedString { appendEmoji(AnnotatedString(text), face) } }, fontSize = 22.sp)
}

private fun copyText(context: android.content.Context, value: String, sensitive: Boolean = false) {
    val clip = android.content.ClipData.newPlainText("Rble", value)
    if (sensitive) {
        clip.description.extras = android.os.PersistableBundle().apply {
            putBoolean("android.content.extra.IS_SENSITIVE", true)
        }
    }
    context.getSystemService(android.content.ClipboardManager::class.java).setPrimaryClip(clip)
    if (android.os.Build.VERSION.SDK_INT < 33) Calls.notice("已复制")
}

@Composable
private fun RemoteAssistCard(invite: RemoteInvite, open: (String) -> Unit) {
    val context = LocalContext.current
    val green = Color(0xff08786b)
    val gradient = androidx.compose.ui.graphics.Brush.linearGradient(listOf(Color(0xffdcf7ed), Color(0xffedf0ff)))
    Column(Modifier.widthIn(max = 324.dp).fillMaxWidth().background(gradient, RoundedCornerShape(16.dp)).padding(13.dp),
        verticalArrangement = Arrangement.spacedBy(11.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(Modifier.size(35.dp).background(green, RoundedCornerShape(10.dp)), contentAlignment = Alignment.Center) {
                Glyph(R.drawable.ic_monitor, size = 21, color = Color.White)
            }
            Text("网易 UU 远程", fontWeight = FontWeight.Bold, color = Color(0xff173f3e))
        }
        Row(horizontalArrangement = Arrangement.spacedBy(7.dp)) {
            listOf("复制 ID" to invite.device, "复制验证码" to invite.code).forEachIndexed { i, (title, value) ->
                Surface(onClick = { copyText(context, value, true) }, modifier = Modifier.weight(1f),
                    color = Color.White, shape = RoundedCornerShape(11.dp)) {
                    Column(Modifier.padding(10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text(title, Modifier.weight(1f), maxLines = 1, fontSize = 12.sp, color = green)
                            Glyph(R.drawable.ic_copy, size = 14, color = green)
                        }
                        Text(if (i == 0) value else "••••••••", fontSize = 15.sp, fontWeight = FontWeight.Bold,
                            maxLines = 1, overflow = TextOverflow.Ellipsis, color = Color(0xff163e3c))
                    }
                }
            }
        }
        Button(onClick = { open(invite.url) }, modifier = Modifier.fillMaxWidth(),
            colors = ButtonDefaults.buttonColors(containerColor = green), shape = RoundedCornerShape(11.dp)) {
            Text("发起远程协助")
            Spacer(Modifier.width(6.dp))
            Glyph(R.drawable.ic_arrow_up_right, size = 16)
        }
    }
}

@Composable
private fun TableCard(code: String, open: (String) -> Unit) {
    val context = LocalContext.current
    val lifecycle by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    var visible by remember(code) { mutableStateOf(false) }
    val room = Tables[code]
    LaunchedEffect(code, visible, lifecycle) {
        if (!visible || lifecycle != Lifecycle.State.RESUMED) return@LaunchedEffect
        kotlinx.coroutines.delay(140)
        while (Calls.current.account != null) {
            Native.command("table_preview", "code" to code)
            kotlinx.coroutines.delay(if (Tables[code]?.state == "missing") 60_000L else 12_000L)
        }
    }
    val watch = room?.watch == true
    val accent = when {
        watch -> Color(0xff5948b9)
        room?.state == "waiting" -> Color(0xff08776a)
        else -> Color(0xff596477)
    }
    val shape = RoundedCornerShape(16.dp)
    val gradient = androidx.compose.ui.graphics.Brush.linearGradient(listOf(
        accent.copy(alpha = 0.12f), accent.copy(alpha = 0.035f), accent.copy(alpha = 0.1f)))
    Column(Modifier.widthIn(max = 326.dp).fillMaxWidth()
        .onVisibilityChanged(minFractionVisible = 0.05f) { visible = it }
        .background(Color.White, shape).background(gradient, shape)
        .border(1.dp, accent.copy(alpha = 0.16f), shape)
        .padding(start = 14.dp, end = 14.dp, top = 4.dp, bottom = 12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("DEND 桌游厅", modifier = Modifier.weight(1f), fontSize = 12.sp,
                fontWeight = FontWeight.SemiBold, color = accent, maxLines = 1)
            Surface(onClick = { copyText(context, code) }, color = Color.White.copy(alpha = 0.85f),
                shape = RoundedCornerShape(8.dp)) {
                Row(Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                    Text(code, fontWeight = FontWeight.Bold, fontSize = 13.sp, color = accent)
                    Glyph(R.drawable.ic_copy, size = 14, color = accent)
                }
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            androidx.compose.foundation.Canvas(Modifier.size(39.dp).graphicsLayer { rotationZ = -9f }) {
                drawRoundRect(accent, cornerRadius = androidx.compose.ui.geometry.CornerRadius(11.dp.toPx()))
                for (x in listOf(0.3f, 0.7f)) for (y in listOf(0.3f, 0.7f)) {
                    drawCircle(Color.White, radius = 3.dp.toPx(),
                        center = androidx.compose.ui.geometry.Offset(size.width * x, size.height * y))
                }
                drawCircle(Color.White, radius = 3.dp.toPx())
            }
            Column(Modifier.weight(1f)) {
                Text(room?.game ?: "桌游邀请", fontSize = 17.sp, fontWeight = FontWeight.Bold,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, color = Color(0xff222741))
                val subtitle = when {
                    room == null -> "正在查询"
                    room.seats.isEmpty() -> room.status
                    else -> "房主  " + room.host.ifEmpty { "未提供" }
                }
                val face = LocalEmojiFont.current
                Text(remember(subtitle, face) { buildAnnotatedString { appendEmoji(AnnotatedString(subtitle), face) } },
                    fontSize = 13.sp, color = Color(0xff515971), maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        Row(Modifier.fillMaxWidth().padding(top = 5.dp), verticalAlignment = Alignment.CenterVertically) {
            if (room != null && room.seats.isNotEmpty()) {
                Glyph(R.drawable.ic_users, size = 16, color = accent)
                Spacer(Modifier.width(5.dp))
                Text(room.seats + " · " + room.status, Modifier.weight(1f), fontSize = 13.sp,
                    fontWeight = FontWeight.Medium, color = accent, maxLines = 1, overflow = TextOverflow.Ellipsis)
            } else Spacer(Modifier.weight(1f))
            Button(onClick = { room?.target?.takeIf(::safeLink)?.let(open) },
                enabled = room != null, colors = ButtonDefaults.buttonColors(containerColor = accent),
                contentPadding = PaddingValues(horizontal = 13.dp), shape = RoundedCornerShape(11.dp)) {
                Glyph(if (watch) R.drawable.ic_eye else R.drawable.ic_arrow_up_right, size = 16)
                Spacer(Modifier.width(5.dp))
                Text(room?.action ?: "查询中", maxLines = 1)
            }
        }
    }
}

@Composable
private fun RichText(message: Message, skin: Decoration?) {
    val font = LocalEmojiFont.current
    val palette = colors
    val context = LocalContext.current
    fun open(target: String) {
        runCatching {
            context.startActivity(Intent(Intent.ACTION_VIEW, target.toUri()).addCategory(Intent.CATEGORY_BROWSABLE))
        }.onFailure { Calls.notice("无法打开链接，请检查是否已安装对应的应用。") }
    }
    message.runs.firstOrNull()?.assist?.let { invite ->
        RemoteAssistCard(invite, ::open)
        return
    }
    val rich = remember(message, font, palette, skin?.ink, skin?.link) {
        buildAnnotatedString {
            for (run in message.runs) {
                val style = SpanStyle(
                    fontWeight = if (run.bold) FontWeight.Bold else null,
                    fontStyle = if (run.italic) FontStyle.Italic else null,
                    fontFamily = if (run.code) FontFamily.Monospace else null,
                    textDecoration = if (run.strike) TextDecoration.LineThrough else null,
                    color = if (run.mention != null) palette.primary else if (run.quote) palette.onSurfaceVariant else skin?.ink ?: palette.onSurface,
                    background = if (run.code) palette.surfaceVariant else androidx.compose.ui.graphics.Color.Transparent,
                )
                withStyle(style) {
                    // The shared core allows app links only on literal, visible URLs.
                    if (run.url.isNotEmpty()) withLink(LinkAnnotation.Url(run.url,
                        TextLinkStyles(SpanStyle(color = skin?.link ?: Color(0xff005fac),
                            fontWeight = FontWeight.SemiBold, textDecoration = TextDecoration.Underline)),
                        LinkInteractionListener { open(run.url) })) {
                        appendEmoji(AnnotatedString(run.player?.label ?: run.text), font)
                    } else appendEmoji(AnnotatedString(run.text), font)
                }
            }
        }
    }
    if (!message.tableOnly && rich.isNotEmpty()) Text(rich, lineHeight = 24.sp, softWrap = true)
    message.tableCode?.let { TableCard(it, ::open) }
    message.runs.forEach { run -> run.player?.let { video -> key(video.src) { InlinePlayer(video, message.id) } } }
    message.card?.let { card ->
        val uri = LocalUriHandler.current
        Surface(shape = RoundedCornerShape(14.dp), color = colors.surfaceContainer) {
            Column(Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row {
                    if (card.icon.isNotEmpty()) ChannelGlyph(card.icon)
                    Text(card.title, fontWeight = FontWeight.SemiBold)
                }
                card.fields.forEach { (label, value) -> Small(label); Text(value) }
                if (safeLink(card.url)) TextButton(onClick = {
                    runCatching { uri.openUri(card.url) }.onFailure { Calls.notice("无法打开链接") }
                }) { Text(card.url.toUri().host.orEmpty() + " ↗") }
            }
        }
    }
}

@Composable
internal fun DeviceMark(platform: String?, tint: Color = colors.onSurfaceVariant) {
    val (icon, name) = when (platform) {
        "windows" -> R.drawable.ic_device_windows to "Windows"
        "macos" -> R.drawable.ic_device_macos to "Mac"
        "android" -> R.drawable.ic_device_android to "Android"
        "ios" -> R.drawable.ic_device_ios to "iOS"
        "watchos" -> R.drawable.ic_device_watchos to "Apple Watch"
        else -> return
    }
    Glyph(icon, name, 16, tint)
}

@Composable
private fun MessagePortrait(item: Message, show: Boolean) {
    if (show) Monogram(item.nickname, size = 38, asset = item.avatar, worn = item.worn, recipient = item.author)
    else Spacer(Modifier.width(38.dp))
}

@Composable
private fun AuthorLines(item: Message, outgoing: Boolean, original: Boolean) {
    var expanded by remember(item.author) { mutableStateOf(false) }
    val titles = item.worn.titles
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val span = maxWidth
        val limit = minOf(88.dp, span * 0.26f)
        val count = minOf(if (span < 238.dp) 1 else 2, titles.size)
        Column(Modifier.fillMaxWidth(), horizontalAlignment = if (outgoing) Alignment.End else Alignment.Start,
            verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                if (count > 0) Row(Modifier.clickable { expanded = true }, horizontalArrangement = Arrangement.spacedBy(2.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    titles.take(count).forEach { TitlePlate(it, limit) }
                    if (titles.size > count) Text("+${titles.size - count}", style = MaterialTheme.typography.labelSmall)
                }
                val mention = MediaFiles.editor.mention?.takeIf { item.author > 0 && item.author != Calls.current.account?.id }
                val hit = if (mention == null) Modifier else Modifier.pointerHoverIcon(PointerIcon.Hand)
                    .clickable(onClickLabel = "提及 ${item.nickname}") { mention(item.author, item.nickname) }
                Text(item.nickname, Modifier.weight(1f, fill = false).then(hit), maxLines = 1, fontWeight = FontWeight.SemiBold,
                    color = colors.onSurfaceVariant, overflow = TextOverflow.Ellipsis, fontSize = 13.sp)
                DeviceMark(item.platform)
                if (item.pinned) Glyph(R.drawable.ic_pin, "已置顶", 14, colors.primary)
                if (original) Text("楼主", color = colors.primary, style = MaterialTheme.typography.labelSmall)
            }
            BadgeLine(item.worn.badges, span) { expanded = true }
        }
    }
    if (expanded) WardrobeDetails(item.worn) { expanded = false }
}

@Composable
private fun Post(item: Message, user: Long, page: Chat, reply: (Message) -> Unit, edit: (Message) -> Unit,
    pinnedView: Boolean, grouped: Boolean) {
    var menu by remember(item.id) { mutableStateOf(false) }
    var remove by remember(item.id) { mutableStateOf(false) }
    var thread by remember(item.id) { mutableStateOf(false) }
    val mine = item.author == user
    val active = item.text != null
    val floor = item.floor
    val outgoing = mine && floor == null
    val identity = floor == null && active && !grouped
    val context = LocalContext.current
    val receipt = remember(item.edited, page.peerRead, item.id, mine, page.mode) {
        val status = if (mine && page.mode == "direct") {
            if ((page.peerRead ?: 0) >= item.id) "  已读" else "  未读"
        } else ""
        (if (item.edited) "已编辑" else "") + status
    }
    val actions = if (active) Modifier.combinedClickable(
        onClickLabel = "消息操作", onLongClickLabel = "消息操作",
        onClick = { menu = true }, onLongClick = { menu = true }) else Modifier
    Row(Modifier.fillMaxWidth().padding(horizontal = if (floor != null) 15.dp else 10.dp,
        vertical = if (floor != null) 12.dp else if (grouped) 1.dp else 4.dp),
        horizontalArrangement = if (outgoing) Arrangement.End else Arrangement.Start) {
        if (floor == null) {
            if (outgoing) Spacer(Modifier.width(24.dp))
            else {
                MessagePortrait(item, identity)
                Spacer(Modifier.width(7.dp))
            }
        }
        Box(if (floor != null) Modifier.fillMaxWidth() else Modifier.weight(1f, fill = false)) {
            val photos = remember(item.files) { item.files.filter { it.picture?.kind == "image" } }
            val photo = active && floor == null && item.runs.isEmpty() && item.quote == null &&
                item.card == null && photos.isNotEmpty() && photos.size == item.files.size
            Column(horizontalAlignment = if (outgoing) Alignment.End else Alignment.Start,
                verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (floor != null) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(9.dp)) {
                        Monogram(item.nickname, size = 36, asset = item.avatar, worn = item.worn, recipient = item.author)
                        Box(Modifier.weight(1f)) {
                            AuthorLines(item, false, page.messages.firstOrNull()?.let { it.floor == 1 && it.author == item.author } == true)
                        }
                        Small("$floor 楼", maxLines = 1)
                    }
                } else if (identity) AuthorLines(item, outgoing, false)
                Bubble(item.worn.bubble.takeIf { floor == null }, mine, floor != null, bare = photo || item.tableOnly || item.runs.firstOrNull()?.assist != null) { style ->
                    Column(actions.testTag("message-${item.id}"), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        if (active) {
                            item.quote?.let { quote ->
                                val id = item.quoteId
                                Small("┃ " + quote, Modifier.background(colors.primary.copy(alpha = 0.09f), RoundedCornerShape(7.dp))
                                    .clickable(enabled = id != null, onClickLabel = "定位原消息") {
                                        Calls.chat(page, obj("kind" to "locate", "id" to id, "origin" to item.id))
                                    }.padding(horizontal = 7.dp, vertical = 5.dp))
                            }
                            RichText(item, style)
                            val group = photos.size >= 3 || photos.size == 2 && item.files.size == 2
                            val open: (Attachment) -> Unit = { MediaFiles.open(it, item.id, pinnedView) }
                            item.files.forEach { file ->
                                if (group && file in photos) {
                                    if (file == photos.first()) PhotoAlbum(photos, open)
                                } else key(file) {
                                    AttachmentTile(file, thumbnailOnly = photo, size = item.imageSizes[file.id], open = open)
                                }
                            }
                        } else Small(if (floor != null) "本楼内容已撤回" else "消息已撤回")
                    }
                }
                if (floor == null && receipt.isNotBlank()) {
                    Text(receipt, color = colors.onSurfaceVariant, style = MaterialTheme.typography.labelSmall)
                }
                if (pinnedView) TextButton(onClick = {
                    Calls.chat(page, obj("kind" to "locate", "id" to item.id))
                }) { Text("查看原消息") }
                if (floor != null) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Small(android.text.format.DateFormat.format("MM月dd日 HH:mm", item.at * 1000).toString() +
                            if (item.edited) " · 已编辑" else "", Modifier.weight(1f), 1)
                        if (active && page.send) TextButton(onClick = { reply(item) }) { Text("回复") }
                    }
                }
            }
            if (active) {
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    Small(android.text.format.DateFormat.format("MM月dd日 HH:mm", item.at * 1000).toString(),
                        Modifier.padding(horizontal = 12.dp, vertical = 4.dp))
                    if (page.send) DropdownMenuItem(text = { Text("引用") }, onClick = { menu = false; reply(item) })
                    val links = (item.runs.map { it.url } + item.card?.url.orEmpty()).filter(String::isNotEmpty).distinct()
                    links.forEachIndexed { index, target ->
                        DropdownMenuItem(text = { Text(if (links.size == 1) "复制链接" else "复制链接 ${index + 1} · ${target.take(36)}", maxLines = 2) }, onClick = {
                            menu = false
                            copyText(context, target)
                        })
                    }
                    if (item.runs.isNotEmpty()) DropdownMenuItem(text = { Text("复制消息") }, onClick = {
                        menu = false
                        if (item.runs.firstOrNull()?.assist != null) copyText(context, item.text.orEmpty(), true)
                        else copyText(context, item.runs.joinToString("") { it.text })
                    })
                    if (page.pin && page.topic == null) DropdownMenuItem(text = { Text(if (item.pinned) "取消置顶" else "频道置顶") }, onClick = {
                        menu = false
                        Calls.chat(page, obj("kind" to "pin", "id" to item.id, "pinned" to !item.pinned))
                    })
                    if (page.topic == null && page.createTopic) {
                        val existing = page.topics.any { it.id == item.id }
                        DropdownMenuItem(text = { Text(if (existing) "查看话题" else "开启子话题") }, onClick = {
                            menu = false
                            if (existing) Calls.browse(page.destination.copy(topic = item.id)) else thread = true
                        })
                    }
                    if (mine && page.send && item.card == null) DropdownMenuItem(text = { Text("编辑") }, onClick = { menu = false; edit(item) })
                    if (mine || page.moderate) DropdownMenuItem(text = { Text("撤回", color = colors.error) },
                        onClick = { menu = false; remove = true })
                }
            }
        }
        if (floor == null) {
            if (outgoing) {
                Spacer(Modifier.width(7.dp))
                MessagePortrait(item, identity)
            } else Spacer(Modifier.width(24.dp))
        }
    }
    if (thread) NewThread(page, item) { thread = false }
    if (remove) AlertDialog(onDismissRequest = { remove = false }, title = { Text("撤回这条消息？") },
        confirmButton = { TextButton(onClick = {
            remove = false; Calls.chat(page, obj("kind" to "withdraw", "id" to item.id))
        }) { Text("撤回") } }, dismissButton = { TextButton(onClick = { remove = false }) { Text("取消") } })
}

private val dateFormat = DateTimeFormatter.ofPattern("yyyy年M月d日")

@Composable
private fun MessageDay(date: LocalDate) {
    val today = LocalDate.now()
    val label = when (date) {
        today -> "今天"
        today.minusDays(1) -> "昨天"
        else -> date.format(dateFormat)
    }
    Box(Modifier.fillMaxWidth().padding(top = 10.dp, bottom = 6.dp), contentAlignment = Alignment.Center) {
        Small(label, Modifier.background(colors.surfaceContainer, RoundedCornerShape(16.dp)).padding(horizontal = 12.dp, vertical = 4.dp))
    }
}

@Composable
private fun SwipeReply(enabled: Boolean, onReply: () -> Unit, content: @Composable () -> Unit) {
    val threshold = with(LocalDensity.current) { 56.dp.toPx() }
    val feedback = LocalHapticFeedback.current
    var distance by remember { mutableFloatStateOf(0f) }
    val drag = rememberDraggableState { delta ->
        val before = distance
        distance = (distance - delta).coerceIn(0f, threshold * 1.3f)
        if (before < threshold && distance >= threshold) feedback.performHapticFeedback(HapticFeedbackType.LongPress)
    }
    Box(Modifier.fillMaxWidth().draggable(drag, Orientation.Horizontal, enabled = enabled,
        onDragStopped = {
            val trigger = distance >= threshold
            distance = 0f
            if (trigger) onReply()
        })) {
        Box(Modifier.align(Alignment.CenterEnd).graphicsLayer { alpha = (distance / threshold).coerceIn(0f, 1f) }
            .padding(end = 16.dp)) {
            Glyph(R.drawable.ic_quote, size = 20, color = colors.primary)
        }
        Box(Modifier.graphicsLayer { translationX = -distance }) { content() }
    }
}

private suspend fun LazyListState.locate(page: Chat, id: Long) {
    val index = page.displayIndex(id) ?: return
    scrollToItem(index, -(layoutInfo.viewportSize.height / 5))
}

private suspend fun LazyListState.latest(page: Chat) {
    if (page.topic == null) scrollToItem(0) else {
        val id = page.messages.lastOrNull()?.id ?: return
        scrollToItem(page.displayIndex(id) ?: return)
        // Also reach the bottom of a reply taller than the viewport.
        layoutInfo.visibleItemsInfo.lastOrNull()?.let { row ->
            scrollBy((row.offset + row.size - layoutInfo.viewportEndOffset + layoutInfo.afterContentPadding)
                .coerceAtLeast(0).toFloat())
        }
    }
}

// Never save the query in Android's saved instance state or in a draft.
private class MessageFinder {
    var query by mutableStateOf("")
        private set
    var request by mutableIntStateOf(0)
        private set

    fun edit(value: String) {
        if (value == query) return
        query = value
        sequence = if (sequence == Int.MAX_VALUE) 1 else sequence + 1
        request = sequence
    }

    fun run(page: Chat) {
        Calls.chat(page, obj("kind" to "find", "request" to request, "query" to query))
    }

    companion object { private var sequence = 0 }
}

@Composable
private fun FindBar(page: Chat, search: MessageFinder, result: MessageMatch?, close: () -> Unit) {
    val focus = remember { FocusRequester() }
    BackHandler(onBack = close)
    LaunchedEffect(Unit) { focus.requestFocus() }
    LaunchedEffect(search.request) {
        if (search.request != 0) {
            kotlinx.coroutines.delay(160)
            search.run(page)
        }
    }
    DisposableEffect(Unit) {
        onDispose { Calls.chat(page, obj("kind" to "find", "request" to 0, "query" to "")) }
    }
    fun step(older: Boolean) {
        if (result != null && result.total > 0) {
            Calls.chat(page, obj("kind" to "find_step", "request" to result.request, "older" to older))
        }
    }
    Row(Modifier.fillMaxWidth().padding(start = 12.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically) {
        OutlinedTextField(search.query, search::edit, Modifier.weight(1f).focusRequester(focus).testTag("find-message"),
            singleLine = true, shape = RoundedCornerShape(20.dp),
            placeholder = { Text("查找已加载的消息", maxLines = 1, overflow = TextOverflow.Ellipsis, fontSize = 14.sp) },
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
            keyboardActions = KeyboardActions(onSearch = { if (result != null) step(true) }))
        if (result != null && search.query.isNotEmpty()) Small(when {
            result.total == 0 -> "无结果"
            result.index == 0 -> "${result.total} 条"
            else -> "${result.index} / ${result.total}"
        }, Modifier.padding(start = 6.dp))
        val enabled = (result?.total ?: 0) > 0
        IconButton(onClick = { step(true) }, enabled = enabled) { Glyph(R.drawable.ic_arrow_up, "上一条匹配消息") }
        IconButton(onClick = { step(false) }, enabled = enabled) { Glyph(R.drawable.ic_arrow_down, "下一条匹配消息") }
        IconButton(onClick = close) { Glyph(R.drawable.ic_x, "关闭查找") }
    }
}

@Composable
internal fun Conversation(state: CallState, channels: () -> Unit) {
    val page = state.chat
    if (page == null) {
        Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.Center, horizontalAlignment = Alignment.CenterHorizontally) {
            Glyph(R.drawable.ic_messages_square, size = 38, color = colors.primary)
            Spacer(Modifier.height(16.dp))
            Text(if (state.selection == null) "选择频道查看消息" else "正在同步频道")
            TextButton(onClick = channels) { Text("查看频道") }
        }
        return
    }
    key(page.destination, page.mode) {
        val lifecycle by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
        val seen = if (page.forum) page.topics.maxOfOrNull { it.id } else null
        LaunchedEffect(seen, lifecycle) {
            if (seen != null && lifecycle == Lifecycle.State.RESUMED && page.topic == null) {
                Calls.chat(page, obj("kind" to "seen", "id" to seen))
            }
        }
        var threads by remember { mutableStateOf(false) }
        if (page.forum || threads) {
            Forum(state, page) { if (threads) threads = false else channels() }
        } else Messages(state, page, channels) { threads = true }
    }
}

@Composable
private fun ConversationHeader(
    state: CallState, page: Chat, pins: Boolean, changePins: (Boolean) -> Unit,
    back: () -> Unit, search: () -> Unit, threads: () -> Unit,
) {
    val lane = state.selected
    val active = state.room?.channel == page.channel
    var menu by remember { mutableStateOf(false) }
    var details by remember { mutableStateOf(false) }
    if (details && lane != null) ChannelDetails(state, lane) { details = false }
    BackHandler(pins) { changePins(false) }
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = {
            if (pins) changePins(false)
            else if (page.topic != null) Calls.browse(page.destination.copy(topic = null))
            else back()
        }) { Glyph(R.drawable.ic_arrow_left, "返回") }
        Row(Modifier.weight(1f).clickable(enabled = lane != null && !pins, onClickLabel = "频道详情") { details = true }
            .heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (lane != null && !pins) ChannelMark(lane, active, 38)
            Column(Modifier.weight(1f)) {
                Text(if (pins) "频道置顶 · ${page.pins.size}" else page.topic?.title ?: lane?.name.orEmpty(),
                    maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.SemiBold, fontSize = 17.sp)
                if (!pins && lane?.peerAway == true) AwayTag()
                if (!pins && lane != null && !lane.direct) {
                    val count = if (active) state.room.people.size else lane.people.size
                    Text(when {
                        page.topic != null -> lane.name
                        count > 0 -> "$count 人在语音中"
                        lane.mode == "voice_only" -> "纯语音"
                        else -> "频道"
                    }, color = if (active) colors.tertiary else colors.onSurfaceVariant,
                        style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
        if (!pins && lane?.join == true && !lane.direct && !lane.forum && !active) {
            IconButton(onClick = { Calls.join(lane.id) }) {
                Glyph(R.drawable.ic_headphones, if (state.inCall) "切换语音" else "加入语音", color = colors.primary)
            }
        }
        if (!pins && page.mode != "voice_only") IconButton(onClick = search) { Glyph(R.drawable.ic_search, "查找已加载的消息") }
        if (page.topic != null) TopicMenu(page, page.topic)
        else if (!pins && lane != null && !lane.direct) {
            Box {
                IconButton(onClick = { menu = true }) { Glyph(R.drawable.ic_ellipsis, "更多频道操作") }
                DropdownMenu(menu, { menu = false }) {
                    DropdownMenuItem(text = { Text("频道详情") }, leadingIcon = { Glyph(R.drawable.ic_info) },
                        onClick = { menu = false; details = true })
                    if (state.media && lane.browse) DropdownMenuItem(text = { Text("频道文件") }, modifier = Modifier.testTag("channel-files"),
                        leadingIcon = { Glyph(R.drawable.ic_folder) }, onClick = { menu = false; ChannelFiles.show(page.instance) })
                    if (page.topics.isNotEmpty()) DropdownMenuItem(text = { Text("子话题") },
                        leadingIcon = { Glyph(R.drawable.ic_messages_square) }, onClick = { menu = false; threads() })
                    if (page.pins.isNotEmpty()) DropdownMenuItem(text = { Text("全部置顶") },
                        leadingIcon = { Glyph(R.drawable.ic_pin) }, onClick = { menu = false; changePins(true) })
                }
            }
        }
    }
    HorizontalDivider(color = colors.outlineVariant)
    if (pins || page.topic != null) return
    val pin = page.pins.firstOrNull()
    if (pin != null || page.announcement.isNotBlank()) {
        Row(Modifier.fillMaxWidth().clickable { if (pin != null) changePins(true) else details = true }
            .heightIn(min = 42.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (pin != null) {
                Glyph(R.drawable.ic_pin, "查看置顶", 16, colors.primary)
                Text("置顶", color = colors.primary, style = MaterialTheme.typography.labelLarge)
                val summary = remember(pin) {
                    pin.card?.title ?: pin.runs.joinToString("") { it.text }.ifBlank { if (pin.files.isNotEmpty()) "附件" else "消息已撤回" }
                }
                Small("${pin.nickname} · $summary", Modifier.weight(1f), 1)
                if (page.pins.size > 1) Small(page.pins.size.toString())
            } else {
                Glyph(R.drawable.ic_megaphone, "公告", 16, colors.primary)
                Small(page.announcement, Modifier.weight(1f), 1)
            }
        }
    }
}

@Composable
private fun Messages(state: CallState, page: Chat, channels: () -> Unit, threads: () -> Unit) {
    val initial = remember { state.reading?.takeIf { page.displayIndex(it.id) != null } }
    val scroll = rememberLazyListState(
        initialFirstVisibleItemIndex = initial?.let { page.displayIndex(it.id) } ?: 0,
        initialFirstVisibleItemScrollOffset = initial?.offset?.coerceAtLeast(0) ?: 0,
    )
    val pinScroll = rememberLazyListState()
    var pins by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val focus = remember { FocusRequester() }
    val editor = MediaFiles.editor
    val reply by editor.reply
    var edit by editor.edit
    var input by editor.text
    var pending by editor.pending
    var submitted by remember { mutableStateOf<String?>(null) }
    val keyboard = androidx.compose.ui.platform.LocalSoftwareKeyboardController.current
    val focusManager = androidx.compose.ui.platform.LocalFocusManager.current
    LaunchedEffect(state.receipt) {
        val result = state.receipt ?: return@LaunchedEffect
        if (result.first == submitted) {
            submitted = null
            if (result.second) {
                focusManager.clearFocus()
                keyboard?.hide()
            }
        }
    }
    val topic = page.topic != null
    val last = page.messages.lastOrNull()?.id
    val lifecycle by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    var previous by remember { mutableStateOf(last) }
    var following by remember { mutableStateOf(!topic && initial == null) }
    var unread by remember {
        mutableIntStateOf(if (initial == null) 0 else page.messages.count { it.id > initial.latest && it.text != null })
    }
    var highlight by remember { mutableStateOf<MessagePosition?>(null) }
    val trail = remember { mutableStateListOf<Long>() }
    var finder by remember { mutableStateOf<MessageFinder?>(null) }
    var focusOnReturn by remember { mutableStateOf(false) }
    fun focusComposer() {
        if (finder == null) focus.requestFocus() else {
            focusOnReturn = true
            finder = null
        }
    }
    val match = state.match?.takeIf { it.request != 0 && it.request == finder?.request }
    LaunchedEffect(page.messages.firstOrNull()?.id, last) {
        if (trail.isNotEmpty()) trail.removeAll { page.displayIndex(it) == null }
    }
    LaunchedEffect(match) {
        val id = match?.selected ?: return@LaunchedEffect
        if (match.jump && page.displayIndex(id) != null) {
            trail.clear()
            highlight = null
            scroll.locate(page, id)
        }
    }
    val atEnd by remember(last, pins, topic) {
        derivedStateOf {
            !pins && last != null && scroll.layoutInfo.visibleItemsInfo.any { it.key == last } &&
                (if (topic) !scroll.canScrollForward else !scroll.canScrollBackward)
        }
    }
    val currentPage by rememberUpdatedState(page)
    LaunchedEffect(scroll, pins, finder != null) {
        if (pins || finder != null) return@LaunchedEffect
        // Listen for entering the edge, not every recomposition of the list.
        snapshotFlow {
            scroll.layoutInfo.visibleItemsInfo.any { it.key == "older" }
        }.collectLatest { visible ->
            if (!visible) return@collectLatest
            kotlinx.coroutines.delay(120)
            val shown = currentPage
            val cursor = shown.before ?: return@collectLatest
            Calls.chat(shown, obj("kind" to "older", "before" to cursor))
        }
    }
    LaunchedEffect(scroll, pins, topic) {
        if (pins) return@LaunchedEffect
        // Use the actual lazy-list key, since a topic heading, a page
        // sentinel and reverse layout can all shift the numeric index.
        snapshotFlow {
            if (scroll.isScrollInProgress) null else {
                val info = scroll.layoutInfo
                // visibleItemsInfo may include a previous row in the outer
                // padding. Use the index/offset pair Compose restores.
                val index = scroll.firstVisibleItemIndex
                val row = info.visibleItemsInfo.firstOrNull { it.index >= index && it.key is Long }
                if (row == null) null
                else if (if (topic) !scroll.canScrollForward else !scroll.canScrollBackward) 0L to 0
                else (row.key as Long) to if (row.index == index) scroll.firstVisibleItemScrollOffset else 0
            }
        }.collectLatest { anchor ->
            if (anchor == null) return@collectLatest
            kotlinx.coroutines.delay(180)
            Calls.rememberReading(currentPage, anchor.first.takeIf { it > 0 }, anchor.second)
        }
    }
    LaunchedEffect(last, atEnd, pins) {
        val old = previous
        previous = last
        if (last != null && old != null && last > old) {
            if (state.messagePosition != null) return@LaunchedEffect
            if (following && !pins && finder == null && !scroll.isScrollInProgress) {
                scroll.latest(page)
                return@LaunchedEffect
            }
            unread += page.messages.count { it.id > old }
        }
        if (!pins) following = atEnd
        if (atEnd) unread = 0
    }
    LaunchedEffect(atEnd, last, lifecycle, pins) {
        if (last != null && atEnd && lifecycle == Lifecycle.State.RESUMED) {
            kotlinx.coroutines.delay(250)
            Calls.chat(page, obj("kind" to "seen", "id" to last))
        }
    }
    val position = state.messagePosition
    LaunchedEffect(position, pins) {
        if (position == null) return@LaunchedEffect
        if (pins) { pins = false; return@LaunchedEffect }
        val id = position.target
        if (id == null) {
            finder = null
            trail.clear()
            highlight = null
            following = true
            unread = 0
            scroll.latest(page)
        } else {
            if (page.displayIndex(id) != null) {
                if (position.origin != null) {
                    trail.remove(position.origin)
                    trail.remove(id)
                    trail.add(position.origin)
                } else trail.clear()
                scroll.locate(page, id)
                highlight = position
            }
        }
        Calls.consumePosition(position)
    }
    LaunchedEffect(highlight) {
        if (highlight != null) { kotlinx.coroutines.delay(1400); highlight = null }
    }
    LaunchedEffect(page.pins.isEmpty()) { if (page.pins.isEmpty()) pins = false }
    Column(Modifier.fillMaxSize().background(colors.surface)) {
        val activeFind = finder
        if (activeFind != null) FindBar(page, activeFind, match) { finder = null }
        else ConversationHeader(state, page, pins, { pins = it }, channels, { finder = MessageFinder() }, threads)
        val rows = if (pins) page.pins else page.messages
        if (topic && activeFind == null) Small("${page.topic.replies} 条回复  " + page.topic.tags.joinToString("  ") { "#$it" },
            Modifier.padding(start = 18.dp, bottom = 8.dp))
        Surface(Modifier.fillMaxWidth().weight(1f), color = if (topic) colors.background else Color(0xFFE6F0F5)) {
            if (rows.isEmpty()) Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Small(if (pins) "暂无置顶消息" else "还没有消息")
            } else Box(Modifier.fillMaxSize()) {
              LazyColumn(state = if (pins) pinScroll else scroll, reverseLayout = !topic,
                  modifier = Modifier.fillMaxSize().testTag("history"), contentPadding = PaddingValues(vertical = 8.dp)) {
                fun androidx.compose.foundation.lazy.LazyListScope.older() {
                    if (page.older && !pins) item("older") {
                        Spacer(Modifier.height(5.dp))
                    }
                }
                fun androidx.compose.foundation.lazy.LazyListScope.row(post: Message, previous: Message? = null) {
                    item(post.id) {
                        val day = remember(post.at) { Instant.ofEpochSecond(post.at).atZone(ZoneId.systemDefault()).toLocalDate() }
                        val sameDay = remember(day, previous?.at) {
                            previous?.let { Instant.ofEpochSecond(it.at).atZone(ZoneId.systemDefault()).toLocalDate() == day } == true
                        }
                        val grouped = !pins && !topic && sameDay && previous != null && post.groupsAfter(previous)
                        val replyTo: (Message) -> Unit = {
                            if (pending == null) {
                                if (edit != null) { editor.reset(); input = "" }
                                editor.quote(it, notify = page.mode != "direct"); edit = null; pins = false
                                focusComposer()
                            }
                        }
                        val editPost: (Message) -> Unit = {
                            if (pending == null) { editor.beginEdit(it); pins = false; focusComposer() }
                        }
                        val highlighted = highlight?.target == post.id && !pins
                        val background = if (match?.selected == post.id && post.text != null) Color(0xFFFFF3CB)
                            else if (highlighted) colors.primaryContainer else if (topic) colors.surface else Color.Transparent
                        val frame = if (topic) Modifier.padding(horizontal = 14.dp, vertical = 5.dp)
                            .background(background, RoundedCornerShape(16.dp)) else Modifier.background(background)
                        Column {
                            if (!pins && !topic && !sameDay) MessageDay(day)
                            Box(frame.testTag("post-${post.id}")) {
                                SwipeReply(page.send && pending == null && edit == null && post.text != null, { replyTo(post) }) {
                                    Post(post, state.account?.id ?: -1, page, replyTo, editPost, pins, grouped)
                                }
                            }
                        }
                    }
                }
                if (topic) {
                    val first = rows.firstOrNull()?.takeIf { it.floor == 1 }
                    if (first != null) row(first)
                    item("replies") {
                        Text("全部回复", Modifier.padding(start = 18.dp, top = 12.dp, bottom = 5.dp),
                            fontWeight = FontWeight.Bold, style = MaterialTheme.typography.titleMedium)
                    }
                    older()
                    rows.drop(if (first == null) 0 else 1).forEach { row(it) }
                } else {
                    for (index in rows.indices.reversed()) row(rows[index], rows.getOrNull(index - 1))
                    older()
                }
              }
              if (!pins) Column(Modifier.align(Alignment.BottomEnd).padding(12.dp),
                  horizontalAlignment = Alignment.CenterHorizontally) {
                  trail.lastOrNull()?.let { id ->
                      SmallFloatingActionButton(onClick = {
                          if (trail.lastOrNull() == id) {
                              trail.removeAt(trail.lastIndex)
                              highlight = MessagePosition(id, null)
                              scope.launch { scroll.locate(page, id) }
                          }
                      }, containerColor = colors.surfaceContainerHigh) { Glyph(R.drawable.ic_forward, "返回引用处") }
                  }
                  if (!atEnd && last != null) BadgedBox(badge = {
                      if (unread > 0) Badge { Text(if (unread > 99) "99+" else unread.toString()) }
                  }) {
                      SmallFloatingActionButton(onClick = {
                          finder = null
                          trail.clear()
                          highlight = null
                          scope.launch { scroll.latest(page) }
                      }, containerColor = colors.surfaceContainerHigh) {
                          Glyph(R.drawable.ic_arrow_down, if (topic) "跳到最新回复" else "跳到最新消息")
                      }
                  }
              }
            }
        }
        if (!pins && activeFind == null && !page.send) Small("当前频道不可发言", Modifier.padding(14.dp))
        if (!pins && activeFind == null && page.send) {
            LaunchedEffect(focusOnReturn) {
                if (focusOnReturn) {
                    focusOnReturn = false
                    focus.requestFocus()
                }
            }
            val label = when {
                edit != null -> "正在编辑"
                reply != null -> "引用 ${reply?.nickname} · ${if (reply?.runs?.firstOrNull()?.assist != null) "UU 远程协助" else reply?.text.orEmpty()}"
                else -> ""
            }
            if (label.isNotEmpty()) Row(Modifier.fillMaxWidth().padding(start = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                Small(label, Modifier.weight(1f), 1)
                IconButton(onClick = {
                    if (edit != null) { editor.reset(); input = "" }
                    editor.quote(null); edit = null
                }, enabled = pending == null) { Glyph(R.drawable.ic_x, "取消") }
            }
            PendingFiles(editor, enabled = pending == null)
            MessageEditor(page, editor, media = state.media, focus = focus) {
                FilledIconButton(onClick = {
                    val nonce = UUID.randomUUID().toString()
                    val body = obj("text" to editor.wire())
                    editor.attach(body)
                    val action: JSONObject = edit?.let { obj("kind" to "edit", "nonce" to nonce, "id" to it.id, "body" to body) }
                        ?: obj("kind" to "send", "message" to obj("nonce" to nonce, "reply_to" to reply?.id, "body" to body))
                    if (Calls.chat(page, action)) {
                        submitted = nonce
                        pending = nonce
                    }
                }, enabled = (input.isNotBlank() || editor.parts.isNotEmpty()) && pending == null && (!MediaFiles.busy || MediaFiles.avatar)) {
                    Glyph(R.drawable.ic_send_horizontal, "发送")
                }
            }
        }
    }
}
