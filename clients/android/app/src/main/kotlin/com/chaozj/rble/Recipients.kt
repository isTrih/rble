package com.chaozj.rble

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

internal data class Recipient(val member: Long?, val kind: String, val name: String, val token: String, val portrait: Portrait? = null) {
    val caption get() = member?.let { "#$it" } ?: if (kind == "role") "角色" else "全员"
}

/** Results are scoped to the current search. A dismissed dialog may never
 * navigate the user when a slow server finally replies. */
internal object Recipients {
    private var sequence = 0
    var items by mutableStateOf(emptyList<Recipient>())
        private set
    var fetching by mutableStateOf(false)
        private set
    var pending by mutableStateOf(false)
        private set
    var destination by mutableStateOf<Destination?>(null)
        private set

    fun clear() {
        sequence = if (sequence == Int.MAX_VALUE) 1 else sequence + 1
        items = emptyList()
        pending = false
        fetching = false
        destination = null
    }

    fun search(query: String, instance: String?) {
        clear()
        fetching = Native.command("targets", "request" to sequence, "query" to query.take(64), "instance" to instance)
    }

    fun receive(id: Int, result: List<Recipient>) {
        if (id != sequence || !fetching) return
        items = result
        fetching = false
    }

    fun direct(member: Long) {
        if (pending || member <= 0 || member == Calls.current.account?.id || Calls.current.account == null) return
        clear()
        val known = Calls.current.places?.firstOrNull { it.direct && it.peer == member && it.browse }
        if (known?.destination != null) {
            destination = known.destination
            return
        }
        pending = Native.command("direct", "request" to sequence, "member" to member)
    }

    fun opened(id: Int, next: Destination?) {
        if (id != sequence || !pending) return
        pending = false
        destination = next?.takeIf { target -> Calls.current.places?.any { it.direct && it.destination == target } == true }
    }
}

@Composable
internal fun NewConversation(initial: String, dismiss: () -> Unit) {
    var query by remember { mutableStateOf(initial.take(64)) }
    LaunchedEffect(query) { Recipients.search(query, null) }
    DisposableEffect(Unit) { onDispose { Recipients.clear() } }
    AlertDialog(onDismissRequest = dismiss, title = { Text("查找成员") }, text = {
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(query, { if (it.length <= 64) query = it }, Modifier.fillMaxWidth(),
                enabled = !Recipients.pending, placeholder = { Text("成员昵称或编号") }, singleLine = true)
            if (Recipients.pending || Recipients.fetching) LinearProgressIndicator(Modifier.fillMaxWidth())
            else if (Recipients.items.isEmpty()) Small("没有匹配的成员")
            LazyColumn(Modifier.heightIn(max = 360.dp)) {
                items(Recipients.items, key = { it.token }) { item ->
                    val member = item.member ?: return@items
                    Row(Modifier.fillMaxWidth().clickable(enabled = !Recipients.pending) { Recipients.direct(member) }
                        .padding(vertical = 9.dp), horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Monogram(item.name, size = 34, asset = item.portrait?.avatar, worn = item.portrait?.worn ?: Worn())
                        Text(item.name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Small(item.caption)
                    }
                }
            }
        }
    }, confirmButton = { TextButton(onClick = dismiss) { Text("取消") } })
}
