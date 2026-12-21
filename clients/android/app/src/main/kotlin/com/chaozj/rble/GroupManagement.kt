package com.chaozj.rble

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject

// A visit refers to a single live voice session. Never reuse it after a
// disconnect, a manual move or a failed request with an uncertain outcome.
@Composable
internal fun VoiceDestination(hub: AdminHub) {
    val member = hub.row
    val page = hub.page
    var current by remember(page.revision) { mutableStateOf<JSONObject?>(null) }
    LaunchedEffect(page.revision) {
        page.loading = true
        current = AdminRequests.send(obj("kind" to "voice_destinations", "id" to member.rowId))
        page.loading = false
    }
    AdminForm {
        val data = current
        val visit = data?.text("visit").orEmpty()
        if (data == null || visit.isEmpty()) {
            if (page.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
            else TextButton(onClick = { page.revision++ }) { Text("重新获取通话信息") }
            return@AdminForm
        }
        val name = member.text("nickname")
        val source = data.text("name")
        AdminLine(name, "当前在「$source」")
        Small("移入频道")
        val destinations = data.entries("destinations")
        if (destinations.isEmpty()) Small("暂无可移入的频道")
        Pane {
            destinations.forEach { target ->
                val to = target.text("name")
                val instance = target.text("instance")
                AdminLine(to, enabled = instance.isNotEmpty() && !hub.busy) {
                    hub.ask("将 $name 从「$source」移入「$to」？") {
                        current = null
                        hub.submit(obj("kind" to "voice_move", "id" to member.rowId,
                            "visit" to visit, "instance" to instance)) { Calls.notice("已移入「$to」") }
                    }
                }
            }
        }
    }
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
