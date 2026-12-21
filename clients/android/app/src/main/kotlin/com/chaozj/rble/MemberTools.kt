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
import android.text.format.Formatter
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState

private val purposes = mapOf("avatar" to "头像", "image" to "图片", "video" to "视频", "cosmetic" to "装扮",
    "icon" to "图标", "theme" to "主题", "release" to "安装包", "patch" to "补丁")
private val mediaStates = mapOf("pending" to "待上传", "publishing" to "确认中", "confirmed" to "已发布",
    "expired" to "已过期", "removed" to "已撤下")

@Composable
internal fun AdminRows(hub: AdminHub) {
    val panel = hub.view
    val tool = panel.tool
    val page = hub.page
    val context = LocalContext.current
    fun size(bytes: Long) = Formatter.formatShortFileSize(context, bytes)
    val create = when (tool) {
        Tool.Invites -> Tool.Invite
        Tool.Roles -> Tool.Role
        Tool.Rules -> Tool.Rule
        Tool.Assets -> Tool.Asset
        else -> null
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (tool == Tool.Users || tool == Tool.Media) item {
            AdminField(if (tool == Tool.Users) "账号、昵称或 ID" else "按成员 ID 筛选", page.query) {
                if (tool != Tool.Media || it.all(Char::isDigit)) page.query = it
            }
        }
        if (tool == Tool.Users && hub.actor.has(4)) item {
            Row(verticalAlignment = Alignment.CenterVertically) {
                FilledTonalButton(enabled = panel.selected.isNotEmpty(), onClick = { hub.open(Tool.Batch) }) {
                    Text("批量管理用户组 · ${panel.selected.size} 人")
                }
                if (panel.selected.isNotEmpty()) TextButton(onClick = { panel.selected.clear() }) { Text("清空") }
            }
        }
        if (create != null) item {
            FilledTonalButton(onClick = { hub.open(create) }) {
                Glyph(R.drawable.ic_plus, size = 17)
                Spacer(Modifier.width(5.dp))
                Text(when (create) {
                    Tool.Role -> "创建角色"
                    Tool.Rule -> "新建规则"
                    Tool.Asset -> "新增装扮"
                    else -> "新建邀请"
                })
            }
        }
        page.totals?.let { totals -> item {
            Pane {
                val limit = totals.number("user_quota_bytes")
                if (limit != null) {
                    AdminLine(if (limit == 0L) "不设个人配额" else "每人配额 " + size(limit),
                        totals.number("total_quota_bytes")?.let { "全站配额 " + size(it) }.orEmpty())
                } else AdminLine("未启用直传")
                AdminLine("已确认 " + size(totals.optLong("used_bytes")),
                    "预留 " + size(totals.optLong("reserved_bytes")) + " · 待清理 " + totals.optLong("awaiting_cleanup"))
            }
        } }
        items(page.rows, key = { it.rowId }) { item ->
            val id = item.rowId
            Pane {
                when (tool) {
                    Tool.Users -> {
                        val status = when {
                            item.optBoolean("disabled") -> "已停用"
                            item.optBoolean("voice_online") -> "语音中"
                            item.optBoolean("ws_online") -> "在线"
                            else -> "离线"
                        }
                        val nickname = item.text("nickname")
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            if (hub.actor.has(4) && id != hub.actor.id && item.optBoolean("can_assign_roles")) {
                                Checkbox(id in panel.selected, { checked ->
                                    if (checked) panel.selected[id] = nickname else panel.selected.remove(id)
                                }, enabled = id in panel.selected || panel.selected.size < 100)
                            }
                            AdminLine(nickname, "@" + item.text("username") + " · Lv." +
                                item.optLong("level") + " · " + status) { hub.open(Tool.Member, item) }
                        }
                    }
                    Tool.Roles -> AdminLine(if (id == 1L) "默认成员" else item.text("name"),
                        "#$id · 优先级 " + item.optLong("priority") +
                        if (hub.editableRole(item, hub.page.rows)) "" else " · 只读") { hub.open(Tool.Role, item) }
                    Tool.Assign -> AssignRole(hub, item)
                    Tool.Rules -> AdminLine((scopes[item.text("scope")] ?: "") + " #" + item.optLong("resource"),
                        (if (item.text("subject") == "role") "角色" else "成员") + " #" + item.optLong("subject_id")) {
                        hub.open(Tool.Rule, item)
                    }
                    Tool.Assets -> AdminLine(item.text("name"), categories[item.text("kind")].orEmpty() + " · #$id · " +
                        if (item.optBoolean("active")) "已上架" else "已下架") { hub.open(Tool.Asset, item) }
                    Tool.Invites -> InvitationRow(hub, item)
                    Tool.Audit -> {
                        val actor = item.number("actor")?.toString() ?: "系统"
                        val target = item.number("target")?.toString() ?: "—"
                        AdminLine(item.text("action") + " · " + item.text("result"),
                            item.dateOf("at") + " · 操作者 $actor · 目标 $target\n" + item.text("request_id"))
                    }
                    Tool.Media -> {
                        val status = item.text("state")
                        val purpose = item.text("purpose")
                        AdminLine("#$id · " + (purposes[purpose] ?: purpose) + " · " + size(item.optLong("bytes")),
                            "成员 " + item.optLong("owner") + " · " + (mediaStates[status] ?: status))
                        if (status == "confirmed") TextButton(onClick = {
                            hub.ask("移除媒体 #$id 及其全部消息引用？") {
                                hub.submit(obj("kind" to "remove_media", "id" to id), false)
                            }
                        }) { Text("移除", color = colors.error) }
                    }
                    else -> Unit
                }
            }
        }
        item { AdminFooter(page) }
    }
}

@Composable
private fun InvitationRow(hub: AdminHub, item: JSONObject) {
    val used = item.optInt("used")
    val total = item.optInt("maxUses")
    val status = when {
        item.optBoolean("revoked") -> "已撤销"
        used >= total -> "已用完"
        item.optLong("expiresAt", Long.MAX_VALUE) <= System.currentTimeMillis() / 1000 -> "已过期"
        else -> ""
    }
    AdminLine(item.text("label").ifBlank { "#" + item.rowId } + "  " + status,
        "$used / $total 次 · " + item.dateOf("expiresAt"))
    if (status.isEmpty()) TextButton(onClick = {
        hub.ask("撤销邀请码 #" + item.rowId + "？") {
            hub.submit(obj("kind" to "revoke_invite", "id" to item.rowId), false)
        }
    }) { Text("撤销", color = colors.error) }
}

@Composable
internal fun EditInvitation(hub: AdminHub) {
    var label by remember { mutableStateOf("") }
    var hours by remember { mutableStateOf("24") }
    var uses by remember { mutableStateOf("1") }
    AdminForm {
        AdminField("备注", label) { label = it }
        AdminField("有效期（1–8760 小时）", hours) { hours = it }
        AdminField("可用次数（1–1000）", uses) { uses = it }
        Button(onClick = {
            hub.submit(obj("kind" to "invite", "label" to label, "hours" to hours.toInt(), "max_uses" to uses.toInt()))
        }, enabled = !hub.busy && (hours.toIntOrNull() ?: 0) in 1..8760 && (uses.toIntOrNull() ?: 0) in 1..1000) {
            Text("生成邀请码")
        }
    }
}

@Composable
internal fun MemberTools(hub: AdminHub) {
    val item = hub.row
    val user = hub.actor
    val id = item.rowId
    val name = item.text("nickname")
    val mine = user.id == id
    fun account(action: String, description: String) {
        val account = item.text("username").let { if (it.isBlank()) "成员 #$id" else "@$it · #$id" }
        hub.ask("$description · $account？") {
            hub.submit(obj("kind" to "account", "action" to action, "id" to id), pop = !user.has(1))
        }
    }
    AdminForm {
        Pane {
            AdminLine(name, "ID $id  " + item.text("username"))
            if (user.has(1)) {
                AdminLine("Lv." + item.optLong("level") + " · " + item.optLong("xp") + " XP", item.text("bio"))
                AdminLine("最近登录", item.dateOf("lastLoginAt"))
                val voice = if (item.isNull("voice_online")) "未知" else if (item.optBoolean("voice_online")) "在线" else "离线"
                AdminLine("语音 $voice", if (item.optBoolean("ws_online")) "消息在线" else "消息离线")
                item.entries("devices").forEach { device ->
                    AdminLine(device.text("platform") + " · " + device.text("app_version"),
                        "图标库 " + device.optLong("icon_pack_version") + " · " + device.dateOf("last_seen"))
                }
            }
            if (mine || user.has(18)) AdminLine("连接记录") { hub.open(Tool.History, item) }
        }
        Pane {
            if (user.has(6)) AdminLine("发放与回收装扮") { hub.open(Tool.Grants, item) }
            if (!mine && user.has(4)) AdminLine("分配角色") { hub.open(Tool.Assign, item) }
            if (!mine && user.has(2)) {
                AdminLine("等级、经验与扩展资料") { hub.open(Tool.Level, item) }
                if (item.optBoolean("can_voice_mute")) {
                    if (item.optBoolean("voice_online")) AdminLine("移动语音频道") { hub.open(Tool.Move, item) }
                    val mute = !item.optBoolean("voice_muted")
                    val label = if (mute) "全服禁麦" else "解除禁麦"
                    AdminLine(label) {
                        hub.ask("$label · $name (#$id)？保留通话和收听，解除限制不会打开成员主动关闭的麦克风。") {
                            hub.submit(obj("kind" to "voice_mute", "muted" to mute, "id" to id), pop = false)
                        }
                    }
                }
                if (!item.optBoolean("disabled")) {
                    AdminLine("强制下线") { account("signout", "让所有设备下线") }
                    AdminLine("重置密码") { account("reset", "使原密码和所有会话立即失效并生成 15 分钟内有效的一次性重置码") }
                    AdminLine("禁用账号") { account("disable", "禁用并断开所有会话") }
                }
                if (!item.has("disabled") || item.optBoolean("disabled")) {
                    AdminLine("启用账号") { account("enable", "重新启用账号") }
                }
            }
        }
    }
}

@Composable
internal fun EditLevel(hub: AdminHub) {
    val item = hub.row
    var level by remember { mutableStateOf(item.text("level")) }
    var xp by remember { mutableStateOf(item.text("xp")) }
    var metadata by remember { mutableStateOf(if (item.has("metadata")) item.formatted("metadata") else "") }
    val valid = (level.isEmpty() || (level.toLongOrNull() ?: -1L) in 0L..1_000_000L) &&
        (xp.isEmpty() || (xp.toLongOrNull() ?: -1L) in 0L..9_007_199_254_740_991L) &&
        (level.isNotEmpty() || xp.isNotEmpty() || metadata.isNotBlank())
    AdminForm {
        AdminField("等级", level) { level = it }
        AdminField("经验", xp) { xp = it }
        AdminField("扩展资料 · JSON", metadata, 10) { metadata = it }
        Button(onClick = {
            val changes = JSONObject()
            level.toLongOrNull()?.let { changes.put("level", it) }
            xp.toLongOrNull()?.let { changes.put("xp", it) }
            if (metadata.isNotBlank()) {
                val details = metadata.asObject()
                if (details == null) {
                    Calls.notice("请检查 JSON 格式。")
                    return@Button
                }
                changes.put("metadata", details)
            }
            hub.submit(obj("kind" to "level", "id" to item.rowId, "body" to changes))
        }, enabled = !hub.busy && valid) { Text("保存") }
    }
}

@Composable
internal fun HistoryRecords(state: CallState, user: Long) {
    val life by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    if (life != Lifecycle.State.RESUMED) return
    var reveal by remember(user) { mutableStateOf(false) }
    DisposableEffect(user) {
        Calls.history(user)
        onDispose { Calls.history(null) }
    }
    if (state.historyTarget != user) return
    LazyColumn(Modifier.fillMaxWidth(), contentPadding = PaddingValues(14.dp)) {
        item { Option("显示完整 IP", reveal) { reveal = it } }
        if (state.history.isEmpty()) item { Small("暂无记录") }
        items(state.history, key = { it.id }) { record ->
            val source = when (record.source) {
                "voice" -> "语音"
                "ws" -> "消息"
                "login" -> "登录"
                "register" -> "注册"
                else -> "连接"
            }
            AdminLine(if (reveal) record.ip else "••••••••",
                listOf(date(record.time), record.region, source).filter(String::isNotBlank).joinToString(" · "))
        }
        if (state.moreHistory) item {
            TextButton(onClick = { Calls.history(user, append = true) }) { Text("加载更早记录") }
        }
    }
}
