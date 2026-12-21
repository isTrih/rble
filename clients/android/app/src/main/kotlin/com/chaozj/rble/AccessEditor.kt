package com.chaozj.rble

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
import org.json.JSONObject
import org.json.JSONArray

internal val scopes = linkedMapOf("channel" to "频道", "server" to "服务器", "group" to "分组（预留）", "resource" to "资源（预留）")
private val bits = listOf("连接语音", "查看成员", "管理账号", "管理邀请", "管理角色", "管理装扮库", "发放与回收装扮",
    "查看审计", "查看频道", "发送消息", "创建话题", "上传媒体", "提及全员", "管理消息",
    "发布配置", "发布版本", "管理插件", "管理机器人", "查看成员 IP", "管理频道", "公共置顶", "管理媒体", "查看运行状态", "上传频道文件")
private val scoped = listOf(0, 8, 9, 10, 11, 12, 13, 20, 23)

internal fun Account.canManageRole(id: Long, priority: Long, mask: Long, highest: Long): Boolean = when (id) {
    1L -> false
    2L -> has(4) && 2L in roles
    else -> has(4) && priority < highest && mask and permissions.inv() == 0L
}

// Editing an implicit default is separate from assigning roles to a person.
internal fun Account.canEditRolePermissions(id: Long, serverAllows: Boolean, protected: Boolean): Boolean =
    has(4) && serverAllows && when (id) {
        1L -> 2L in roles
        2L -> false
        else -> !protected
    }

internal fun Account.canOverride(subject: String, id: Long): Boolean =
    has(4) && id > 0 && (subject == "user" || subject == "role" && id != 2L && (id != 1L || 2L in roles))

private fun AdminHub.allows(role: JSONObject, roles: List<JSONObject>): Boolean {
    val highest = roles.filter { it.rowId in actor.roles }.maxOfOrNull { it.optLong("priority") } ?: 0
    return actor.canManageRole(role.rowId, role.optLong("priority"), role.optLong("permissions"), highest)
}

internal fun AdminHub.editableRole(role: JSONObject, list: List<JSONObject>): Boolean {
    val allowed = if (role.has("can_edit_permissions")) role.optBoolean("can_edit_permissions") else allows(role, list)
    return actor.canEditRolePermissions(role.rowId, allowed, role.optBoolean("protected"))
}

@Composable
internal fun AssignRole(hub: AdminHub, role: JSONObject) {
    val member = hub.row
    val id = role.rowId
    val canEdit = hub.allows(role, hub.page.rows) && !hub.busy
    var assigned by remember(member.rowId, id) { mutableStateOf(id in member.ids("roles") || id == 1L) }
    val name = if (id == 1L) "默认成员" else role.text("name")
    fun assign(add: Boolean) {
        hub.ask((if (add) "授予" else "移除") + " $name 并使成员重新登录？") {
            hub.submit(obj("kind" to "assign", "user" to member.rowId, "role" to id, "grant" to add), false) { assigned = add }
        }
    }
    if (member.has("roles") || !canEdit) {
        AdminLine(name, if (assigned) "已分配" else "未分配", canEdit) { assign(!assigned) }
    } else {
        AdminLine(name)
        Row {
            TextButton(onClick = { assign(true) }) { Text("授予") }
            TextButton(onClick = { assign(false) }) { Text("移除") }
        }
    }
}

@Composable
internal fun EditRole(hub: AdminHub) {
    val original = hub.row
    val member = original.rowId == 1L
    val readonly = !hub.actor.has(4) || original.has("id") && !hub.editableRole(original, hub.parent?.page?.rows.orEmpty())
    var name by remember { mutableStateOf(original.text("name")) }
    var priority by remember { mutableStateOf(original.optInt("priority", 10).toString()) }
    var mask by remember { mutableLongStateOf(original.optLong("permissions")) }
    var metadata by remember { mutableStateOf(original.formatted("metadata")) }
    fun save() {
        if (readonly || hub.busy) return
        val meta = metadata.asObject() ?: return Calls.notice("请检查 JSON 格式。")
        val level = priority.toIntOrNull() ?: return
        hub.submit(obj("kind" to "role", "id" to original.number("id"),
            "body" to obj("name" to name, "priority" to level, "permissions" to mask.toString(), "metadata" to meta)))
    }
    AdminForm {
        if (member) {
            AdminLine("默认成员", if (readonly) "仅 Owner 可修改默认权限。" else "适用于所有现有成员和新成员。频道和个人的权限覆写仍会生效。")
        } else {
            AdminField("角色名称", name, enabled = !readonly) { name = it }
            AdminField("优先级", priority, enabled = !readonly) { priority = it }
        }
        Pane {
            bits.forEachIndexed { index, label ->
                val bit = 1L shl index
                val canEdit = !readonly && index != 18 && hub.actor.has(index)
                Row(Modifier.fillMaxWidth().clickable(enabled = canEdit) { mask = mask xor bit }
                    .padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(label, Modifier.weight(1f))
                    Switch(mask and bit != 0L, { mask = mask xor bit }, enabled = canEdit)
                }
            }
        }
        if (!member) AdminField("扩展资料 · JSON", metadata, 8, !readonly) { metadata = it }
        if (!readonly) Button(onClick = {
            if (member) hub.ask("将默认权限应用到所有现有成员和新成员？") { save() } else save()
        }, enabled = !hub.busy && name.isNotBlank() && if (member) {
            priority == "0" && mask != original.optLong("permissions")
        } else (priority.toIntOrNull() ?: 0) in 1..999999) { Text(if (member) "保存默认权限" else "保存角色") }
        if (!readonly && original.rowId > 2 && original.optBoolean("can_edit_permissions") && !original.optBoolean("protected")) {
            TextButton(enabled = !hub.busy, onClick = {
                hub.ask("删除「${original.text("name")}」？涉及 ${original.optLong("member_count")} 位成员。" +
                    "将移除该组的权限覆写和装扮绑定，保留个人发放。受影响的成员需要重新登录。") {
                    hub.submit(obj("kind" to "delete_role", "id" to original.rowId))
                }
            }) { Text("删除用户组", color = colors.error) }
        }
    }
}

@Composable
internal fun EditRule(hub: AdminHub, places: List<Place>) {
    val rule = hub.row
    val creating = !rule.has("id")
    var scope by remember { mutableStateOf(rule.text("scope").ifBlank { "channel" }) }
    var resource by remember { mutableStateOf(rule.optLong("resource").toString()) }
    var subject by remember { mutableStateOf(rule.text("subject").ifBlank { "role" }) }
    var target by remember { mutableStateOf(rule.optLong("subject_id", 1).toString()) }
    var allow by remember { mutableLongStateOf(rule.optLong("allow")) }
    var deny by remember { mutableLongStateOf(rule.optLong("deny")) }
    val subjectId = target.toLongOrNull() ?: 0L
    val editable = hub.actor.canOverride(subject, subjectId) &&
        (rule.optLong("allow") or rule.optLong("deny")) and hub.actor.permissions.inv() == 0L
    fun save(remove: Boolean) {
        if (!editable || hub.busy) return
        val body = obj("scope" to scope, "resource" to resource.toLong(), "subject" to subject, "subject_id" to target.toLong(),
            "allow" to if (remove) "0" else allow.toString(), "deny" to if (remove) "0" else deny.toString())
        hub.submit(obj("kind" to "override", "body" to body))
    }
    AdminForm {
        Pane {
            Choices("范围", scope, scopes, creating) { scope = it; resource = if (it == "server") "1" else "0" }
            if (scope == "channel") Choices("频道", resource, places.filter { it.id != null }.associate {
                it.id.toString() to it.name
            }, creating) { resource = it }
            Choices("对象", subject, mapOf("role" to "角色", "user" to "成员"), creating) { subject = it }
        }
        if (scope != "server") AdminField("资源 ID", resource, enabled = creating) { resource = it }
        AdminField("对象 ID", target, enabled = creating) { target = it }
        if (!editable && subject == "role" && subjectId in 1L..2L) {
            Text(if (subjectId == 2L) "Owner 权限不可覆写。" else "仅 Owner 可覆写默认成员权限。")
        }
        Pane {
            for (index in scoped) {
                val bit = 1L shl index
                val current = when {
                    deny and bit != 0L -> "deny"
                    allow and bit != 0L -> "allow"
                    else -> "inherit"
                }
                Choices(bits[index], current, linkedMapOf("inherit" to "继承", "allow" to "允许", "deny" to "拒绝"),
                    editable && hub.actor.has(index)) {
                    allow = if (it == "allow") allow or bit else allow and bit.inv()
                    deny = if (it == "deny") deny or bit else deny and bit.inv()
                }
            }
        }
        Button(enabled = editable && !hub.busy && (allow or deny) != 0L &&
            (resource.toLongOrNull() ?: -1) >= 0 && (target.toLongOrNull() ?: -1) > 0, onClick = { save(false) }) { Text("保存规则") }
        if (!creating && editable) TextButton(onClick = { hub.ask("移除规则并恢复继承？") { save(true) } }) {
            Text("移除规则", color = colors.error)
        }
    }
}
