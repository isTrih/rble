package com.chaozj.rble

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import java.util.UUID
import org.json.JSONArray

private fun tags(text: String) = JSONArray(text.split(' ', ',', '，').filter { it.isNotBlank() }.distinct())

@Composable
internal fun TopicMenu(page: Chat, item: Topic) {
    if (!page.pin && !page.moderate) return
    var open by remember { mutableStateOf(false) }
    fun update(key: String, value: Boolean) {
        open = false
        Calls.chat(page, obj("kind" to "topic_settings", "id" to item.id, "settings" to obj(key to value)))
    }
    Box {
        IconButton(onClick = { open = true }) { Glyph(R.drawable.ic_ellipsis, "管理讨论") }
        DropdownMenu(open, onDismissRequest = { open = false }) {
            if (page.pin) DropdownMenuItem(text = { Text(if (item.pinned) "取消置顶" else "置顶") },
                onClick = { update("pinned", !item.pinned) })
            if (page.moderate) {
                DropdownMenuItem(text = { Text(if (item.locked) "解锁" else "锁定") },
                    onClick = { update("locked", !item.locked) })
                DropdownMenuItem(text = { Text(if (item.archived) "恢复讨论" else "归档") },
                    onClick = { update("archived", !item.archived) })
            }
        }
    }
}

@Composable
internal fun NewThread(page: Chat, post: Message, close: () -> Unit) {
    var title by remember { mutableStateOf("") }
    var labels by remember { mutableStateOf("") }
    AlertDialog(onDismissRequest = close, title = { Text("开启子话题") }, text = {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Small(post.nickname + " · " + post.text.orEmpty())
            OutlinedTextField(title, { title = it }, label = { Text("话题标题") }, singleLine = true)
            OutlinedTextField(labels, { labels = it }, label = { Text("标签，用空格分隔") }, singleLine = true)
        }
    }, confirmButton = { TextButton(enabled = title.isNotBlank(), onClick = {
        val draft = obj("title" to title, "tags" to tags(labels), "source" to post.id)
        if (Calls.chat(page, obj("kind" to "start_topic", "nonce" to UUID.randomUUID().toString(), "draft" to draft))) close()
    }) { Text("创建") } }, dismissButton = { TextButton(onClick = close) { Text("取消") } })
}

@Composable
internal fun Forum(state: CallState, page: Chat, back: () -> Unit) {
    val editor = MediaFiles.editor
    var writing by editor.writing
    val pending by editor.pending
    val returnToList = { if (writing) writing = false else back() }
    BackHandler { returnToList() }
    Column(Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = returnToList) { Glyph(R.drawable.ic_arrow_left, "返回") }
            Text(if (writing) "发布帖子" else state.selected?.name.orEmpty(), Modifier.weight(1f),
                style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, maxLines = 1)
            if (state.media && !writing) FilesButton(page.destination.instance)
            if (!page.forum) Small("子话题")
        }
        if (writing && page.forum && page.createTopic) {
            var title by editor.title
            var labels by editor.tags
            val body by editor.text
            Column(Modifier.padding(15.dp).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(title, { title = it }, Modifier.fillMaxWidth(), label = { Text("帖子标题") },
                    enabled = pending == null, singleLine = true)
                OutlinedTextField(labels, { labels = it }, Modifier.fillMaxWidth(), label = { Text("标签，用空格分隔") },
                    enabled = pending == null, singleLine = true)
                MessageEditor(page, editor, post = true)
                PendingFiles(editor, pending == null)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (state.media && page.upload) MediaPicker(false, pending == null && editor.parts.size < 4)
                    Spacer(Modifier.weight(1f))
                    Button(enabled = pending == null && title.isNotBlank() && (body.isNotBlank() || editor.parts.isNotEmpty())
                        && !MediaFiles.busy, onClick = {
                        val nonce = UUID.randomUUID().toString()
                        val post = obj("nonce" to nonce, "body" to obj("text" to editor.wire()).also(editor::attach))
                        val draft = obj("post" to post, "title" to title, "tags" to tags(labels))
                        if (Calls.chat(page, obj("kind" to "start_topic", "nonce" to nonce, "draft" to draft))) {
                            editor.pending.value = nonce
                        }
                    }) { Text("发布") }
                }
            }
        } else {
            LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (page.announcement.isNotEmpty()) item { Small(page.announcement) }
                if (page.topics.isEmpty()) item { Small("暂无讨论") }
                items(page.topics, key = { it.id }) { item ->
                    Pane {
                        Row(Modifier.fillMaxWidth().clickable { Calls.browse(page.destination.copy(topic = item.id)) }
                            .padding(start = 16.dp, end = 6.dp, top = 14.dp, bottom = 14.dp)) {
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(7.dp)) {
                                Row(horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment = Alignment.CenterVertically) {
                                    if (MediaFiles.hasDraft(page.destination.copy(topic = item.id))) {
                                        Text("草稿", color = colors.primary, style = MaterialTheme.typography.labelLarge)
                                    }
                                    if (item.pinned) Glyph(R.drawable.ic_pin, "置顶", 16, colors.primary)
                                    if (item.locked) Glyph(R.drawable.ic_lock_keyhole, "锁定", 16)
                                    if (item.archived) Small("已归档")
                                    Text(item.title, fontWeight = FontWeight.Bold, maxLines = 2)
                                }
                                if (item.tags.isNotEmpty()) Text(item.tags.joinToString("  ") { "#$it" },
                                    color = colors.primary, style = MaterialTheme.typography.labelMedium, maxLines = 1)
                                Small(item.summary, maxLines = 3)
                                Small(item.author + "   ·   " + item.replies + " 条回复")
                            }
                            TopicMenu(page, item)
                        }
                    }
                }
                if (page.moreTopics) item { TextButton(onClick = {
                    Calls.chat(page, obj("kind" to "more_topics"))
                }) { Text("更多讨论") } }
            }
            if (page.forum && page.createTopic) Button(onClick = { writing = true }, modifier = Modifier.padding(10.dp)) {
                Glyph(R.drawable.ic_square_pen, size = 18)
                Spacer(Modifier.width(6.dp))
                Text("发布帖子")
            }
        }
    }
}
