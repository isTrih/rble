package com.chaozj.rble

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

// Only rows for which the server sent an explicit capability expose this menu.
@Composable
internal fun ParticipantActions(member: Occupant, source: String) {
    val muted = member.managedMute ?: return
    if (source.isBlank() || member.id == Calls.current.account?.id) return
    var state by remember(member.id, source, muted) { mutableStateOf("") }
    var busy by remember(member.id, source) { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val muteLabel = if (muted) "解除管理员闭麦" else "管理员闭麦"
    fun apply(action: JSONObject) {
        if (busy) return
        busy = true
        state = ""
        scope.launch {
            try {
                val result = AdminRequests.send(action)
                Native.command("refresh_community")
                if (result == null) Calls.notice("未确认结果，请刷新名单。")
            } finally { busy = false }
        }
    }
    Box {
        IconButton(onClick = { state = "menu" }, enabled = !busy, modifier = Modifier.size(38.dp)) {
            Glyph(if (muted) R.drawable.ic_mic_off else R.drawable.ic_ellipsis, "管理通话", 20,
                if (muted) colors.error else colors.primary)
        }
        DropdownMenu(expanded = state == "menu", onDismissRequest = { state = "" }) {
            DropdownMenuItem(text = { Text(muteLabel) }, onClick = { state = "mute" })
            DropdownMenuItem(text = { Text("移动到语音频道") }, onClick = { state = "move" })
        }
    }
    if (state == "mute") {
        AlertDialog(onDismissRequest = { state = "" }, title = { Text("$muteLabel · " + member.name) },
            text = { Text("对该成员的所有频道生效，不改变对方自己的麦克风设置。") },
            confirmButton = { TextButton(onClick = {
                apply(obj("kind" to "voice_mute", "id" to member.id, "muted" to !muted))
            }) { Text(muteLabel) } },
            dismissButton = { TextButton(onClick = { state = "" }) { Text("取消") } })
    }
    if (state == "move") key(member.id, source) {
        VoiceDestination(member, source, { state = "" }, ::apply)
    }
}

// One visit, one source and only destinations returned by the server.
@Composable
private fun VoiceDestination(member: Occupant, source: String, close: () -> Unit, move: (JSONObject) -> Unit) {
    var loading by remember { mutableStateOf(true) }
    var data by remember { mutableStateOf<JSONObject?>(null) }
    var target by remember { mutableStateOf<JSONObject?>(null) }
    LaunchedEffect(member.id, source) {
        data = AdminRequests.send(obj("kind" to "voice_destinations", "id" to member.id))
            ?.takeIf { it.text("source") == source && it.text("visit").isNotEmpty() }
        loading = false
    }
    val choices = data?.entries("destinations").orEmpty().filter {
        it.text("instance").isNotEmpty() && it.text("instance") != source
    }
    val choice = target
    AlertDialog(onDismissRequest = close, title = { Text("移动 " + member.name) }, text = {
        when {
            loading -> LinearProgressIndicator(Modifier.fillMaxWidth())
            data == null -> Text("通话可能已变化，请刷新名单。")
            choices.isEmpty() -> Text("暂无可移入的频道")
            choice != null -> Text("移入「" + choice.text("name") + "」？")
            else -> LazyColumn(Modifier.heightIn(max = 340.dp)) {
                items(choices, key = { it.text("instance") }) { row ->
                    TextButton(onClick = { target = row }) { Text(row.text("name")) }
                }
            }
        }
    }, confirmButton = {
        if (choice != null && choices.contains(choice)) TextButton(onClick = {
            move(obj("kind" to "voice_move", "id" to member.id, "visit" to data?.text("visit"),
                "instance" to choice.text("instance")))
        }) { Text("移动") }
    }, dismissButton = { TextButton(onClick = close) { Text("取消") } })
}

@Composable
internal fun BatchMemberships(hub: AdminHub) {
    val users = hub.parent?.selected ?: return
    val page = hub.page
    val roles = page.rows.filter { it.rowId > 2 && it.optBoolean("can_edit_permissions") &&
        !it.optBoolean("protected") && hub.editableRole(it, page.rows) }
    val changes = remember(page.revision) { mutableStateMapOf<Long, String>() }
    val choices = mapOf("" to "不变", "add" to "加入", "remove" to "移出")
    var expanded by remember { mutableStateOf(false) }
    val ready = !hub.busy && !page.loading && !page.failed && users.size in 1..100 &&
        hub.actor.id !in users && changes.size in 1..16 && roles.map { it.rowId }.containsAll(changes.keys)
    AdminForm {
        Pane {
            AdminLine("已选择 ${users.size} 位成员", if (expanded) "收起" else "查看名单") { expanded = !expanded }
            if (expanded) users.forEach { (id, name) -> AdminLine("$name · #$id") }
        }
        Small("自建用户组")
        Pane {
            roles.forEach { role ->
                val id = role.rowId
                Choices(role.text("name"), changes[id].orEmpty(), choices,
                    !hub.busy && (id in changes || changes.size < 16)) { value ->
                    if (value.isEmpty()) changes.remove(id) else changes[id] = value
                }
            }
            if (page.loading || page.failed) AdminFooter(page)
            else if (roles.isEmpty()) AdminLine("没有可管理的自建用户组")
        }
        Button(enabled = ready, onClick = {
            val request = obj("kind" to "batch_roles", "users" to JSONArray(users.keys.sorted()),
                "add" to JSONArray(changes.filterValues { it == "add" }.keys.sorted()),
                "remove" to JSONArray(changes.filterValues { it == "remove" }.keys.sorted()))
            hub.ask("为 ${users.size} 位成员调整 ${changes.size} 个用户组？只有分组发生变化的成员需要重新登录，进行中的通话也会断开。") {
                hub.submit(request) { result ->
                    users.clear()
                    Calls.notice("已调整 ${result.optInt("affected")} 位成员，${result.optInt("unchanged")} 位无需更改。")
                }
            }
        }) { Text("应用更改") }
    }
}

private val JSONObject.groupLabel get() = if (rowId == 1L) "默认成员" else text("name")

@Composable
internal fun GroupGifts(hub: AdminHub) {
    val catalog = hub.page
    var data by remember(catalog.revision) { mutableStateOf<JSONObject?>(null) }
    var loading by remember(catalog.revision) { mutableStateOf(true) }
    var selected by remember { mutableLongStateOf(0L) }
    var mode by remember { mutableStateOf("bind") }
    var days by remember { mutableStateOf("") }
    LaunchedEffect(catalog.revision) {
        data = AdminRequests.send(obj("kind" to "role_grants"))
        loading = false
    }
    if (loading) return LinearProgressIndicator(Modifier.fillMaxWidth())
    val groups = data ?: return TextButton(onClick = { catalog.revision++ }) { Text("重新载入用户组") }
    val roles = groups.entries("roles")
    val role = roles.firstOrNull { it.rowId == selected }
    val bindings = groups.entries("grants").filter { it.optLong("role_id") == selected }
    val individual = mode == "individual"
    val effect = if (individual) "仅发给当前成员，离组后保留。" else "新成员自动获得，离组后收回组内授权。"
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(14.dp),
        verticalArrangement = Arrangement.spacedBy(9.dp)) {
        item {
            Pane {
                Choices("用户组", role?.rowId?.toString().orEmpty(), mapOf("" to "请选择") +
                    roles.associate { it.rowId.toString() to "${it.groupLabel} · ${it.optInt("members")} 人" },
                    !hub.busy) { selected = it.toLongOrNull() ?: 0L }
            }
        }
        if (role == null) return@LazyColumn
        if (bindings.isNotEmpty()) item { Small("随组发放") }
        items(bindings, key = { "binding" + it.rowId }) { grant ->
            Pane {
                val expiry = if (grant.isNull("expires_at")) "长期有效" else grant.dateOf("expires_at")
                AdminLine(grant.text("name"), "$expiry · 解除绑定", !hub.busy) {
                    hub.ask("解除「${role.groupLabel}」与「${grant.text("name")}」的绑定？不影响个人发放和其他组的授权。") {
                        hub.submit(obj("kind" to "unbind", "id" to grant.rowId), false) { Calls.notice("已解除绑定") }
                    }
                }
            }
        }
        item {
            Pane {
                Choices("发放方式", mode, mapOf("bind" to "绑定用户组", "individual" to "批量发给个人"), !hub.busy) { mode = it }
                Small(effect, Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
            }
        }
        item { AdminField("有效天数，留空长期有效", days, enabled = !hub.busy) { days = it } }
        item { Small("选择装扮") }
        items(catalog.rows, key = { "item" + it.rowId }) { cosmetic ->
            val bound = !individual && bindings.any { it.optLong("cosmetic_id") == cosmetic.rowId }
            val valid = days.isBlank() || (days.toIntOrNull() ?: 0) in 1..36500
            val title = cosmetic.text("name")
            Pane {
                AdminLine(title, if (bound) "已绑定" else categories[cosmetic.text("kind")].orEmpty(),
                    valid && !bound && !hub.busy && !catalog.failed && !catalog.loading) {
                    val duration = if (days.isBlank()) "长期" else "$days 天"
                    hub.ask("向「${role.groupLabel}」发放「$title」？共 ${role.optInt("members")} 人，有效期 $duration。$effect") {
                        val expiry = days.toLongOrNull()?.let { System.currentTimeMillis() / 1000 + it * 86400 }
                        hub.submit(obj("kind" to "distribute", "role_id" to role.rowId, "cosmetic_id" to cosmetic.rowId,
                            "mode" to mode, "expires_at" to expiry), false) { result ->
                            Calls.notice("已发放给 ${result.optInt("affected")} 位成员")
                        }
                    }
                }
            }
        }
        item { AdminFooter(catalog) }
    }
}
