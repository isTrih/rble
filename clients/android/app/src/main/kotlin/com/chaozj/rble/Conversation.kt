package com.chaozj.rble

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.unit.em
import android.icu.lang.UCharacter
import android.icu.lang.UProperty
import android.icu.text.BreakIterator
import androidx.core.net.toUri
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.focus.focusRequester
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalDensity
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

private object GlyphCache : LruCache<String, Bitmap>(2 * 1024 * 1024) {
    override fun sizeOf(key: String, value: Bitmap) = value.allocationByteCount
    override fun create(key: String) = Native.emoji(key)?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
}

@Composable
internal fun ChannelGlyph(text: String) {
    val image = remember(text) { GlyphCache[text]?.asImageBitmap() }
    if (image == null) Text(text, fontFamily = LocalEmojiFont.current, fontSize = 22.sp)
    else Image(image, text, Modifier.size(26.dp))
}

private fun AnnotatedString.Builder.appendEmoji(
    text: String, font: FontFamily, icons: MutableMap<String, InlineTextContent>,
) {
    val iterator = BreakIterator.getCharacterInstance()
    iterator.setText(text)
    var start = iterator.first()
    while (true) {
        val end = iterator.next()
        if (end == BreakIterator.DONE) break
        val cp = text.codePointAt(start)
        val emoji = UCharacter.hasBinaryProperty(cp, UProperty.EMOJI_PRESENTATION) ||
            UCharacter.hasBinaryProperty(cp, UProperty.EXTENDED_PICTOGRAPHIC) ||
            (end - start > 1 && text[start + 1] == '\uFE0F')
        if (!emoji) append(text, start, end) else {
            val cluster = text.substring(start, end)
            if (cluster !in icons && icons.size < 48) {
                GlyphCache[cluster]?.let { bitmap ->
                    val picture = bitmap.asImageBitmap()
                    icons[cluster] = InlineTextContent(Placeholder(1.18.em, 1.18.em, PlaceholderVerticalAlign.TextCenter)) {
                        Image(picture, contentDescription = null, Modifier.fillMaxSize())
                    }
                }
            }
            if (cluster in icons) appendInlineContent(cluster, cluster)
            else withStyle(SpanStyle(fontFamily = font)) { append(text, start, end) }
        }
        start = end
    }
}

@Composable
private fun RichText(message: Message, skin: Decoration?) {
    val font = LocalEmojiFont.current
    val palette = colors
    val (rich, icons) = remember(message, font, palette, skin?.ink, skin?.link) {
        val inline = mutableMapOf<String, InlineTextContent>()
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
                    if (safeLink(run.url)) withLink(LinkAnnotation.Url(run.url,
                        TextLinkStyles(SpanStyle(color = skin?.link ?: palette.primary, textDecoration = TextDecoration.Underline)))) {
                        appendEmoji(run.text, font, inline)
                    } else appendEmoji(run.text, font, inline)
                }
            }
        } to inline
    }
    if (rich.isNotEmpty()) Text(rich, inlineContent = icons, lineHeight = 24.sp)
    message.card?.let { card ->
        val uri = LocalUriHandler.current
        Surface(shape = RoundedCornerShape(14.dp), color = colors.surfaceContainer) {
            Column(Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row {
                    if (card.icon.isNotEmpty()) Text(card.icon + " ", fontFamily = font)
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
private fun Post(item: Message, user: Long, page: Chat, reply: (Message) -> Unit, edit: (Message) -> Unit,
    pinnedView: Boolean, grouped: Boolean) {
    var menu by remember { mutableStateOf(false) }
    var remove by remember { mutableStateOf(false) }
    var thread by remember { mutableStateOf(false) }
    val mine = item.author == user
    val active = item.text != null
    Row(Modifier.fillMaxWidth().padding(horizontal = 15.dp, vertical = if (grouped) 3.dp else 9.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        if (grouped) Text(clock(item.at * 1000), modifier = Modifier.width(36.dp).padding(top = 6.dp),
            color = colors.onSurfaceVariant, style = MaterialTheme.typography.labelSmall, maxLines = 1)
        else Monogram(item.nickname, size = 36, asset = item.avatar, worn = item.worn)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (!grouped) Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(item.nickname, Modifier.weight(1f, fill = false), maxLines = 1, fontWeight = FontWeight.SemiBold,
                    overflow = TextOverflow.Ellipsis, fontSize = 14.sp)
                if (item.floor != null) {
                    if (page.messages.firstOrNull()?.let { it.floor == 1 && it.author == item.author } == true) {
                        Text("楼主", color = colors.primary, style = MaterialTheme.typography.labelSmall)
                    }
                    Small("${item.floor} 楼", maxLines = 1)
                }
                if (item.pinned) Glyph(R.drawable.ic_pin, "已置顶", 15, colors.primary)
                if (item.floor == null) Small(clock(item.at * 1000) + if (item.edited) " · 已编辑" else "", maxLines = 1)
            }
            if (!grouped) Nameplate(item.worn) else if (item.edited) Small("已编辑", maxLines = 1)
            if (active) {
                Bubble(item.worn.bubble.takeIf { item.floor == null }) { style ->
                    item.quote?.let { quote ->
                        val id = item.quoteId
                        Small("┃ " + quote, Modifier.clickable(enabled = id != null, onClickLabel = "定位原消息") {
                            Calls.chat(page, obj("kind" to "locate", "id" to id, "origin" to item.id))
                        }.padding(vertical = 5.dp))
                    }
                    RichText(item, style)
                    item.files.forEach { AttachmentTile(it) }
                }
            } else Small(if (item.floor != null) "本楼内容已撤回" else "消息已撤回")
            if (pinnedView) TextButton(onClick = {
                Calls.chat(page, obj("kind" to "locate", "id" to item.id))
            }) { Text("查看原消息") }
            if (item.floor != null) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Small(android.text.format.DateFormat.format("MM月dd日 HH:mm", item.at * 1000).toString() +
                        if (item.edited) " · 已编辑" else "", Modifier.weight(1f), 1)
                    if (active && page.send) TextButton(onClick = { reply(item) }) { Text("回复") }
                }
            } else if (mine && active && page.mode == "direct") {
                Small(if ((page.peerRead ?: 0) >= item.id) "已读" else "未读")
            }
        }
        if (active && (page.send || page.pin || page.moderate || mine)) {
            Box {
                IconButton(onClick = { menu = true }, modifier = Modifier.size(32.dp)) {
                    Glyph(R.drawable.ic_ellipsis, "消息操作", 18, colors.onSurfaceVariant)
                }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    if (page.send) DropdownMenuItem(text = { Text("引用") }, onClick = { menu = false; reply(item) })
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
    var reply by editor.reply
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
    LaunchedEffect(scroll, pins, topic) {
        if (pins) return@LaunchedEffect
        // Use the actual lazy-list key, since a topic heading, a page
        // button and reverse layout can all shift the numeric index.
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
    Column(Modifier.fillMaxSize()) {
        val activeFind = finder
        if (activeFind != null) FindBar(page, activeFind, match) { finder = null }
        else Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp),
            verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = { if (page.topic != null) Calls.browse(page.destination.copy(topic = null)) else channels() }) {
                Glyph(R.drawable.ic_arrow_left, "返回")
            }
            Text(page.topic?.title ?: state.selected?.name.orEmpty(), Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                fontWeight = FontWeight.Bold, fontSize = 21.sp)
            if (!pins && page.mode != "voice_only") IconButton(onClick = { finder = MessageFinder() }) {
                Glyph(R.drawable.ic_search, "查找已加载的消息")
            }
            if (state.media && state.selected?.mode != "direct") FilesButton(page.destination.instance)
            if (page.topic != null) TopicMenu(page, page.topic)
            else if (page.mode != "direct") {
                if (page.topics.isNotEmpty()) TextButton(onClick = threads) { Text("话题") }
                TextButton(onClick = { pins = !pins }) {
                Glyph(R.drawable.ic_pin, size = 16)
                    Text(if (pins) " 全部消息" else " 置顶 ${page.pins.size}")
                }
            }
        }
        if (activeFind == null && page.topic == null && page.announcement.isNotEmpty()) Small(page.announcement, Modifier.padding(16.dp, 4.dp, 16.dp, 10.dp))
        val rows = if (pins) page.pins else page.messages
        if (topic && activeFind == null) Small("${page.topic.replies} 条回复  " + page.topic.tags.joinToString("  ") { "#$it" },
            Modifier.padding(start = 18.dp, bottom = 8.dp))
        Surface(Modifier.fillMaxWidth().weight(1f), color = if (topic) colors.background else colors.surface) {
            if (rows.isEmpty()) Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Small(if (pins) "暂无置顶消息" else "还没有消息")
            } else Box(Modifier.fillMaxSize()) {
              LazyColumn(state = if (pins) pinScroll else scroll, reverseLayout = !topic,
                  modifier = Modifier.fillMaxSize().testTag("history"), contentPadding = PaddingValues(vertical = 8.dp)) {
                fun androidx.compose.foundation.lazy.LazyListScope.older() {
                    if (page.older && !pins) item("older") {
                        TextButton(onClick = { Calls.chat(page, obj("kind" to "older")) }, modifier = Modifier.fillMaxWidth()) {
                            Text(if (topic) "加载更早的楼层" else "加载更早消息")
                        }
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
                                reply = it; edit = null; pins = false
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
        if (activeFind == null && !page.send) Small("当前频道不可发言", Modifier.padding(14.dp))
        if (activeFind == null && page.send) {
            LaunchedEffect(focusOnReturn) {
                if (focusOnReturn) {
                    focusOnReturn = false
                    focus.requestFocus()
                }
            }
            val label = when {
                edit != null -> "正在编辑"
                reply != null -> "引用 ${reply?.nickname} · ${reply?.text.orEmpty()}"
                else -> ""
            }
            if (label.isNotEmpty()) Row(Modifier.fillMaxWidth().padding(start = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                Small(label, Modifier.weight(1f), 1)
                IconButton(onClick = {
                    if (edit != null) { editor.reset(); input = "" }
                    reply = null; edit = null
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
