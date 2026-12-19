package com.chaozj.rble

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.foundation.Image
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.unit.em
import android.icu.lang.UCharacter
import android.icu.lang.UProperty
import android.icu.text.BreakIterator
import androidx.core.net.toUri
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.UUID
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
private fun RichText(message: Message) {
    val font = LocalEmojiFont.current
    val palette = colors
    val (rich, icons) = remember(message, font, palette) {
        val inline = mutableMapOf<String, InlineTextContent>()
        buildAnnotatedString {
            for (run in message.runs) {
                val style = SpanStyle(
                    fontWeight = if (run.bold) FontWeight.Bold else null,
                    fontStyle = if (run.italic) FontStyle.Italic else null,
                    fontFamily = if (run.code) FontFamily.Monospace else null,
                    textDecoration = if (run.strike) TextDecoration.LineThrough else null,
                    color = if (run.quote) palette.onSurfaceVariant else palette.onSurface,
                    background = if (run.code) palette.surfaceVariant else androidx.compose.ui.graphics.Color.Transparent,
                )
                withStyle(style) {
                    if (safeLink(run.url)) withLink(LinkAnnotation.Url(run.url,
                        TextLinkStyles(SpanStyle(color = palette.primary, textDecoration = TextDecoration.Underline)))) {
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
private fun Post(item: Message, user: Long, page: Chat, reply: (Message) -> Unit, edit: (Message) -> Unit) {
    var menu by remember { mutableStateOf(false) }
    var remove by remember { mutableStateOf(false) }
    var thread by remember { mutableStateOf(false) }
    val mine = item.author == user
    val active = item.text != null
    Row(Modifier.fillMaxWidth().padding(horizontal = 15.dp, vertical = 9.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Monogram(item.nickname, size = 36, asset = item.avatar)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(item.nickname, Modifier.weight(1f, fill = false), maxLines = 1, fontWeight = FontWeight.SemiBold,
                    overflow = TextOverflow.Ellipsis, fontSize = 14.sp)
                if (item.pinned) Glyph(R.drawable.ic_pin, "已置顶", 15, colors.primary)
                Small(clock(item.at * 1000) + if (item.edited) " · 已编辑" else "", maxLines = 1)
            }
            if (active) {
                item.quote?.let { Small("┃ " + it) }
                RichText(item)
                item.files.forEach { AttachmentTile(it) }
            } else Small("消息已撤回")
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
    key(page.destination) {
        val lifecycle by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
        val seen = if (page.forum) page.topics.maxOfOrNull { it.id } else page.messages.lastOrNull()?.id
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
    val scroll = rememberLazyListState()
    var pins by remember { mutableStateOf(false) }
    val editor = MediaFiles.editor
    var reply by editor.reply
    var edit by editor.edit
    var input by editor.text
    var pending by editor.pending
    var submitted by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(state.receipt) {
        val receipt = state.receipt
        if (receipt != null && receipt.first == submitted && receipt.second) {
            pins = false
            scroll.scrollToItem(0)
        }
    }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(start = 18.dp, end = 10.dp),
            verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = { if (page.topic != null) Calls.browse(page.destination.copy(topic = null)) else channels() }) {
                Glyph(R.drawable.ic_arrow_left, "返回")
            }
            Text(page.topic?.title ?: state.selected?.name.orEmpty(), Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                fontWeight = FontWeight.Bold, fontSize = 21.sp)
            if (state.media && state.selected?.mode != "direct") FilesButton(page.destination.instance)
            if (page.topic != null) TopicMenu(page, page.topic)
            else {
                if (page.topics.isNotEmpty()) TextButton(onClick = threads) { Text("话题") }
                TextButton(onClick = { pins = !pins }) {
                Glyph(R.drawable.ic_pin, size = 16)
                    Text(if (pins) " 全部消息" else " 置顶 ${page.pins.size}")
                }
            }
        }
        if (page.topic == null && page.announcement.isNotEmpty()) Small(page.announcement, Modifier.padding(16.dp, 4.dp, 16.dp, 10.dp))
        val rows = if (pins) page.pins else page.messages
        Surface(Modifier.fillMaxWidth().weight(1f), color = colors.surface) {
            if (rows.isEmpty()) Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Small(if (pins) "暂无置顶消息" else "还没有消息")
            } else LazyColumn(state = scroll, reverseLayout = true, contentPadding = PaddingValues(vertical = 8.dp)) {
                items(rows.asReversed(), key = { it.id }) { post ->
                    Post(post, state.account?.id ?: -1, page, { if (pending == null) {
                        if (edit != null) { editor.reset(); input = "" }
                        reply = it; edit = null; pins = false
                    } }, {
                        if (pending == null) { editor.reset(it.files); edit = it; reply = null; input = it.text.orEmpty(); pins = false }
                    })
                }
                if (page.older && !pins) item {
                    TextButton(onClick = { Calls.chat(page, obj("kind" to "older")) }, modifier = Modifier.fillMaxWidth()) {
                        Text("加载更早消息")
                    }
                }
            }
        }
        if (!page.send) Small("当前频道不可发言", Modifier.padding(14.dp))
        else {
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
            Row(Modifier.fillMaxWidth().padding(vertical = 8.dp, horizontal = 5.dp), verticalAlignment = Alignment.CenterVertically) {
                if (page.upload) AddContent(pending == null)
                if (state.media && page.upload) MediaPicker(avatar = false, enabled = pending == null && editor.parts.size < 4)
                OutlinedTextField(input, { if (it.length <= 4000) input = it }, Modifier.weight(1f),
                    placeholder = { Text(if (page.topic == null) "发送消息" else "回复讨论") }, shape = RoundedCornerShape(18.dp), maxLines = 4, enabled = pending == null)
                FilledIconButton(onClick = {
                    val nonce = UUID.randomUUID().toString()
                    val body = obj("text" to input)
                    editor.attach(body)
                    val action: JSONObject = edit?.let { obj("kind" to "edit", "nonce" to nonce, "id" to it.id, "body" to body) }
                        ?: obj("kind" to "send", "message" to obj("nonce" to nonce, "reply_to" to reply?.id, "body" to body))
                    if (Calls.chat(page, action)) { pending = nonce; submitted = nonce }
                }, enabled = (input.isNotBlank() || editor.parts.isNotEmpty()) && pending == null && (!MediaFiles.busy || MediaFiles.avatar)) {
                    Glyph(R.drawable.ic_send_horizontal, "发送")
                }
            }
        }
    }
}
