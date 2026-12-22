package com.chaozj.rble

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

internal fun TextFieldValue.mentionAtCursor(): Int? {
    if (!selection.collapsed || selection.start == 0) return null
    val index = text.lastIndexOf('@', selection.start - 1)
    if (index < 0 || selection.start - index > 65) return null
    if (index > 0 && text[index - 1].let { it.code < 128 && it.isLetterOrDigit() }) return null
    if (text.substring(index + 1, selection.start).any { it.isWhitespace() || it in "{},，。、\u2063" }) return null
    return index
}

internal fun TextFieldValue.replace(start: Int, value: String, end: Int = selection.max,
    select: TextRange = TextRange(start + value.length)) =
    TextFieldValue(text.replaceRange(start, end, value), select)

internal fun TextFieldValue.format(left: String, right: String = left): TextFieldValue {
    val start = selection.min
    val end = selection.max
    return replace(start, left + text.substring(start, end) + right, end,
        TextRange(start + left.length, end + left.length))
}

internal fun TextFieldValue.quoteLines(): TextFieldValue {
    val start = text.take(selection.min).lastIndexOf('\n') + 1
    return replace(start, "> " + text.substring(start, selection.max).replace("\n", "\n> "))
}

@Composable
private fun Candidates(select: (Recipient) -> Unit) {
    LazyRow(Modifier.fillMaxWidth().heightIn(min = 46.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (Recipients.fetching) item { CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) }
        else if (Recipients.items.isEmpty()) item { Small("没有可提及的成员") }
        items(Recipients.items, key = { it.token }) { item ->
            Surface(onClick = { select(item) }, color = colors.primaryContainer, shape = RoundedCornerShape(12.dp)) {
                Column(Modifier.widthIn(max = 160.dp).padding(horizontal = 12.dp, vertical = 4.dp)) {
                    Text(item.name, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(item.caption, style = MaterialTheme.typography.labelSmall)
                }
            }
        }
    }
}

/** The Rust service parses the same safe markup for posts and replies. Keep
 * Android's composing range intact during IME edits (including Pinyin). */
@Composable
internal fun MessageEditor(page: Chat, editor: ChatEditor, post: Boolean = false,
    media: Boolean = false, focus: FocusRequester = remember { FocusRequester() }, send: @Composable () -> Unit = {}) {
    val enabled = editor.pending.value == null
    var formats by remember { mutableStateOf(false) }
    var field by remember(editor, editor.edit.value) {
        mutableStateOf(TextFieldValue(editor.text.value, TextRange(editor.text.value.length)))
    }
    val input = if (field.text == editor.text.value) field
        else TextFieldValue(editor.text.value, TextRange(editor.text.value.length))
    val mention = if (page.mode == "direct" || !enabled) null else input.mentionAtCursor()
    val term = mention?.let { input.text.substring(it + 1, input.selection.start) }
    LaunchedEffect(page.instance, term) {
        if (term == null) Recipients.clear() else Recipients.search(term, page.instance)
    }
    DisposableEffect(Unit) { onDispose { Recipients.clear() } }
    fun change(next: TextFieldValue, returnFocus: Boolean = true) {
        if (!enabled || next.text.length > 4000) return
        field = next
        editor.text.value = next.text
        if (returnFocus) focus.requestFocus()
    }
    // Bind to the visible composer only, keeping the IME selection and draft intact.
    val insert by rememberUpdatedState<(Long, String) -> Unit> { id, name ->
        val before = input.text.getOrNull(input.selection.min - 1)
        val space = if (before != null && before.code < 128 && before.isLetterOrDigit()) " " else ""
        change(input.replace(input.selection.min, space + editor.bind(name, "@{member:$id}") + " "))
    }
    DisposableEffect(editor, enabled, page.send, page.mode, post) {
        if (!post && enabled && page.send && page.mode != "direct") editor.mention = { id, name -> insert(id, name) }
        onDispose { editor.mention = null }
    }
    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp, horizontal = if (post) 0.dp else 5.dp)) {
        if (mention != null) Candidates { item ->
            change(input.replace(mention, editor.bind(item.name, item.token) + " "))
        }
        LaunchedEffect(enabled) { if (!enabled) formats = false }
        if (formats || post) Row(Modifier.horizontalScroll(rememberScrollState()), verticalAlignment = Alignment.CenterVertically) {
            if (page.mode != "direct") IconButton({
                val before = input.text.getOrNull(input.selection.min - 1)
                val insert = if (before != null && before.code < 128 && before.isLetterOrDigit()) " @" else "@"
                change(input.replace(input.selection.min, insert))
            }, enabled = enabled) { Glyph(R.drawable.ic_at_sign, "提及") }
            IconButton({ change(input.format("**")) }, enabled = enabled) { Glyph(R.drawable.ic_bold, "加粗") }
            IconButton({ change(input.format("*")) }, enabled = enabled) { Glyph(R.drawable.ic_italic, "斜体") }
            IconButton({ change(input.format("~~")) }, enabled = enabled) { Glyph(R.drawable.ic_strikethrough, "删除线") }
            IconButton({ change(input.format("`")) }, enabled = enabled) { Glyph(R.drawable.ic_code, "行内代码") }
            IconButton({ change(input.quoteLines()) }, enabled = enabled) { Glyph(R.drawable.ic_quote, "引用段落") }
            TextButton({ change(input.format("\n```\n")) }, enabled = enabled) { Text("代码块") }
        }
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            if (!post) IconButton({ formats = !formats }, enabled = enabled) {
                Text("Aa", color = if (formats) colors.primary else colors.onSurface,
                    modifier = Modifier.testTag("text-formats"), style = MaterialTheme.typography.titleMedium)
            }
            if (media && !post && page.upload) MediaPicker(false, enabled && editor.parts.size < 4)
            OutlinedTextField(input, { change(it, false) }, Modifier.weight(1f).focusRequester(focus).testTag("composer"),
                visualTransformation = emojiInput(),
                placeholder = { Text(if (post) "正文" else if (page.topic == null) "发送消息" else "回复帖子") },
                shape = RoundedCornerShape(if (post) 16.dp else 24.dp),
                colors = OutlinedTextFieldDefaults.colors(
                    unfocusedContainerColor = colors.surfaceContainer, focusedContainerColor = colors.surfaceContainer,
                    unfocusedBorderColor = androidx.compose.ui.graphics.Color.Transparent, focusedBorderColor = colors.primaryContainer),
                enabled = enabled, minLines = if (post) 5 else 1, maxLines = if (post) 12 else 4)
            send()
        }
    }
}
