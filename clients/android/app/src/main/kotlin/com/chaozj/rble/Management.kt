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
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.os.PersistableBundle
import android.os.Handler
import android.os.Looper
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.*
import java.util.UUID

/** Requests are correlated on the main thread. Issued codes never enter
 * CallState, saved state, a notification, or the credential store. */
internal object AdminRequests {
    private val pending = mutableMapOf<Int, CompletableDeferred<JSONObject?>>()
    private var serial = 0
    fun receive(request: Int, value: JSONObject?) { pending.remove(request)?.complete(value) }
    fun clear() {
        val all = pending.values.toList()
        pending.clear()
        all.forEach { it.complete(null) }
    }
    suspend fun send(action: JSONObject): JSONObject? {
        val account = Calls.current.account ?: return null
        if (!account.manages) return null
        val id = ++serial
        val reply = CompletableDeferred<JSONObject?>()
        pending[id] = reply
        try {
            if (!Native.command("manage", "request" to id, "action" to action)) return null
            return withTimeout(20000L) { reply.await() }?.takeIf { Calls.current.account?.id == account.id }
        } catch (_: TimeoutCancellationException) {
            Calls.notice("响应超时，请刷新确认操作结果。")
            return null
        } finally { pending.remove(id) }
    }
}

internal val JSONObject.rowId: Long get() = number("grant_id") ?: optLong("id")
internal fun JSONObject.entries(key: String) = rows(key) { it }
internal fun JSONObject.formatted(key: String) = optJSONObject(key)?.toString(2) ?: "{}"
internal fun JSONObject.dateOf(key: String) = number(key)?.let(::date) ?: "—"
internal fun String.asObject() = runCatching { JSONObject(this) }.getOrNull()

internal class AdminList(val resource: String, val user: Long? = null) {
    var rows by mutableStateOf(emptyList<JSONObject>())
    var totals by mutableStateOf<JSONObject?>(null)
    var query by mutableStateOf("")
    var loading by mutableStateOf(false)
    var failed by mutableStateOf(false)
    var more by mutableStateOf(false)
    var revision by mutableIntStateOf(0)
    private var generation = 0
    suspend fun load(append: Boolean = false) {
        val request = ++generation
        loading = true
        val cursor = if (append) rows.lastOrNull()?.rowId ?: 0 else 0
        try {
            val data = AdminRequests.send(obj("kind" to "list", "resource" to resource,
                "cursor" to cursor, "user" to user, "q" to query.trim()))
            if (generation != request) return
            failed = data == null
            if (data == null) return
            val key = if (resource in setOf("media", "catalog", "cosmetics")) "items" else resource
            val chunk = data.entries(key)
            rows = if (append) (rows + chunk).distinctBy { it.rowId } else chunk
            totals = data.optJSONObject("totals")
            more = chunk.size == 50 && resource != "roles" && chunk.last().rowId != cursor
        } finally {
            if (generation == request) loading = false
        }
    }
}

internal enum class Tool(val label: String, val bit: Int = -1, val resource: String = "") {
    Home("管理中心"), Users("成员管理", 1, "users"), Invites("邀请码", 3, "invites"),
    Roles("角色与权限", 4, "roles"), Rules("权限覆写", 4, "overrides"),
    Channels("频道与论坛", 19), Assets("装扮库", 5, "cosmetics"), Media("媒体存储", 21, "media"),
    Releases("版本分发", 15), Plugins("插件", 16), Bots("机器人", 17),
    Config("客户端云控", 14), Status("运行状态", 22), Audit("操作审计", 7, "audit"), Member("成员详情"), Level("等级与经验"), Assign("分配角色", resource = "roles"),
    Grants("发放与回收", resource = "grants"), History("连接记录"), Invite("新建邀请"),
    Batch("批量管理用户组", 4, "roles"), Move("移动语音频道", 2), GroupGifts("按组发放装扮", 6, "catalog"),
    Role("角色设置"), Rule("访问规则"), Asset("装扮设置"), Layout("频道排版"), Channel("频道设置")
}

internal class Panel(val tool: Tool, item: JSONObject = JSONObject()) {
    val selected = mutableStateMapOf<Long, String>()
    var row by mutableStateOf(item)
    val page = AdminList(tool.resource, item.rowId.takeIf { tool == Tool.Grants })
}

internal class AdminHub(val actor: Account, private val scope: CoroutineScope, val close: () -> Unit) {
    private val stack = mutableStateListOf(Panel(Tool.Home))
    val view get() = stack.last()
    val parent get() = stack.getOrNull(stack.lastIndex - 1)
    val page get() = view.page
    val row get() = view.row
    var confirm by mutableStateOf<Pair<String, () -> Unit>?>(null)
    var secret by mutableStateOf<JSONObject?>(null)
    var foreground = false
    var busy by mutableStateOf(false)
    fun open(tool: Tool, item: JSONObject = JSONObject()) {
        if (!busy && (tool.bit < 0 || actor.has(tool.bit))) stack.add(Panel(tool, item))
    }
    var interceptBack: (() -> Unit)? = null
    fun back() {
        if (busy) return
        interceptBack?.let { it(); return }
        pop()
    }
    fun pop() {
        if (stack.size > 1) stack.removeAt(stack.lastIndex) else close()
    }
    fun ask(title: String, yes: () -> Unit) { confirm = title to yes }
    fun submit(action: JSONObject, pop: Boolean = true, success: (JSONObject) -> Unit = {}) {
        if (busy) return
        busy = true
        scope.launch {
            try {
                val data = AdminRequests.send(action) ?: return@launch
                // A generic success callback can retain the result as a list row.
                // Only the foreground secure dialog may keep an issued credential.
                for (field in listOf("code", "resetCode", "token")) {
                    val value = data.remove(field) as? String ?: continue
                    val expiry = if (field == "token") "expires_at" else "expiresAt"
                    if (foreground) secret = obj(field to value, expiry to data.optLong(expiry))
                }
                if (pop && stack.size > 1) stack.removeAt(stack.lastIndex)
                success(data)
                page.revision++
                // Keep second and later pages in sync without relying on a stale navigation row.
                val target = stack.lastOrNull { it.tool == Tool.Member }
                if (target != null && actor.has(1)) {
                    val id = target.row.rowId
                    AdminRequests.send(obj("kind" to "list", "resource" to "users", "cursor" to id - 1, "q" to id.toString()))
                        ?.entries("users")?.firstOrNull { it.rowId == id }?.let { target.row = it }
                }
            } finally { busy = false }
        }
    }
}

@Composable
internal fun AdminLine(title: String, detail: String = "", enabled: Boolean = true, action: (() -> Unit)? = null) {
    val touch = if (action != null) Modifier.clickable(enabled = enabled, onClick = action) else Modifier
    Row(Modifier.fillMaxWidth().then(touch).padding(horizontal = 16.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(title, fontWeight = FontWeight.Medium, color = if (enabled) colors.onSurface else colors.outline)
            if (detail.isNotBlank()) Small(detail, maxLines = 4)
        }
        if (action != null) Glyph(if (enabled) R.drawable.ic_chevron_right else R.drawable.ic_lock_keyhole,
            size = 17, color = colors.onSurfaceVariant)
    }
}

@Composable
internal fun AdminField(label: String, value: String, lines: Int = 1, enabled: Boolean = true, change: (String) -> Unit) {
    OutlinedTextField(value, change, Modifier.fillMaxWidth(), label = { Text(label) }, enabled = enabled,
        minLines = lines.coerceAtMost(3), maxLines = lines, singleLine = lines == 1)
}

@Composable
internal fun Choices(label: String, selected: String, items: Map<String, String>, enabled: Boolean = true, pick: (String) -> Unit) {
    var menu by remember { mutableStateOf(false) }
    Box {
        AdminLine(label, items[selected] ?: selected, enabled) { menu = true }
        DropdownMenu(menu, onDismissRequest = { menu = false }) {
            items.forEach { (id, name) ->
                DropdownMenuItem(text = { Text(name) }, onClick = { menu = false; pick(id) })
            }
        }
    }
}

@Composable
internal fun AdminFooter(page: AdminList) {
    val scope = rememberCoroutineScope()
    when {
        page.loading -> LinearProgressIndicator(Modifier.fillMaxWidth())
        page.failed -> TextButton(onClick = { page.revision++ }) { Text("重新载入") }
        page.more -> TextButton(onClick = { scope.launch { page.load(true) } }) { Text("加载更多") }
        page.rows.isEmpty() -> Small("暂无记录", Modifier.padding(16.dp))
    }
}

@Composable
internal fun AdminForm(content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp), content = content)
}

private val secure = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn)

@Composable
private fun OneTimeCode(data: JSONObject, close: () -> Unit) {
    val app = LocalContext.current.applicationContext
    val bot = data.has("token")
    val code = data.text("code").ifEmpty { data.text("resetCode") }.ifEmpty { data.text("token") }
    var revealed by remember { mutableStateOf(false) }
    var copied by remember { mutableStateOf(false) }
    AlertDialog(onDismissRequest = close, properties = secure,
        title = { Text(if (bot) "机器人令牌" else if (data.has("code")) "邀请码" else "密码重置码") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (revealed) Text(code, fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace)
                TextButton(onClick = { revealed = !revealed }) { Text(if (revealed) "隐藏" else "显示") }
                Small(data.dateOf(if (bot) "expires_at" else "expiresAt") + " 失效 · 关闭后不再显示")
            }
        },
        dismissButton = { TextButton(onClick = close) { Text("完成") } },
        confirmButton = { TextButton(onClick = {
            val clipboard = app.getSystemService(ClipboardManager::class.java)
            val label = UUID.randomUUID().toString()
            val clip = ClipData.newPlainText(label, code)
            clip.description.extras = PersistableBundle().apply {
                val key = if (android.os.Build.VERSION.SDK_INT >= 33) ClipDescription.EXTRA_IS_SENSITIVE
                    else "android.content.extra.IS_SENSITIVE"
                putBoolean(key, true)
            }
            clipboard.setPrimaryClip(clip)
            copied = true
            Handler(Looper.getMainLooper()).postDelayed({
                if (clipboard.primaryClipDescription?.label == label) clipboard.clearPrimaryClip()
            }, 60_000)
        }) { Text(if (copied) "已复制" else "复制") } })
}

@Composable
internal fun Management(state: CallState, account: Account, close: () -> Unit) {
    val life by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val scope = rememberCoroutineScope()
    val hub = remember(account.id, account.permissions, account.roles) { AdminHub(account, scope, close) }
    // Keep the secure dialog in composition across the system document picker.
    // Ephemeral credentials must be discarded on any loss of foreground.
    val foreground = life == Lifecycle.State.RESUMED
    SideEffect {
        hub.foreground = foreground
        if (!foreground) hub.secret = null
    }
    val panel = hub.view
    val page = panel.page
    val tool = panel.tool
    Dialog(onDismissRequest = hub::back, properties = DialogProperties(usePlatformDefaultWidth = false,
        securePolicy = SecureFlagPolicy.SecureOn)) {
        Surface(color = colors.background, modifier = Modifier.widthIn(max = 720.dp).fillMaxSize()) {
            Column(Modifier.safeDrawingPadding().imePadding()) {
                Row(Modifier.fillMaxWidth().padding(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    IconButton(onClick = hub::back) { Glyph(R.drawable.ic_arrow_left, "返回") }
                    Text(tool.label, Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                    if (tool.resource.isNotEmpty() || tool == Tool.Status || tool == Tool.Move) TextButton(enabled = !hub.busy, onClick = { page.revision++ }) { Text("刷新") }
                }
                if (hub.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (state.notice.isNotEmpty()) Text(state.notice, Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                    style = MaterialTheme.typography.bodyMedium, color = colors.primary)
                key(panel) {
                    if (tool.resource.isNotEmpty()) LaunchedEffect(page.query, page.revision) {
                        if (page.query.isNotEmpty()) delay(280)
                        page.load()
                    }
                    Box(Modifier.weight(1f)) {
                        when (tool) {
                            Tool.Home -> AdminHome(hub)
                            Tool.Status -> ServerStatus(hub)
                            Tool.Config -> RemoteConfigAdmin(hub)
                            Tool.Releases -> ReleaseAdmin(hub)
                            Tool.Plugins, Tool.Bots -> ExtensionsAdmin(hub, tool == Tool.Plugins)
                            Tool.Member -> MemberTools(hub)
                            Tool.History -> HistoryRecords(state, hub.row.rowId)
                            Tool.Level -> EditLevel(hub)
                            Tool.Invite -> EditInvitation(hub)
                            Tool.Role -> EditRole(hub)
                            Tool.Rule -> EditRule(hub, state.places.orEmpty())
                            Tool.Grants -> MemberGrants(hub)
                            Tool.GroupGifts -> GroupGifts(hub)
                            Tool.Move -> VoiceDestination(hub)
                            Tool.Batch -> BatchMemberships(hub)
                            Tool.Asset -> EditAsset(hub)
                            Tool.Channels, Tool.Channel, Tool.Layout -> ChannelTools(hub, state)
                            else -> AdminRows(hub)
                        }
                    }
                }
            }
        }
        hub.confirm?.let { (title, action) ->
            AlertDialog(onDismissRequest = { hub.confirm = null }, properties = secure,
                title = { Text(title) }, confirmButton = { TextButton(onClick = {
                    hub.confirm = null
                    action()
                }) { Text("确认", color = colors.error) } },
                dismissButton = { TextButton(onClick = { hub.confirm = null }) { Text("取消") } })
        }
        if (foreground) hub.secret?.let { OneTimeCode(it) { hub.secret = null } }
    }
}

@Composable
private fun ServerStatus(hub: AdminHub) {
    if (!hub.actor.has(22)) return
    val page = hub.page
    var sample by remember { mutableStateOf<JSONObject?>(null) }
    LaunchedEffect(page.revision) {
        page.loading = true
        sample = AdminRequests.send(obj("kind" to "status"))
        page.loading = false
    }
    val data = sample
    if (data == null) {
        if (page.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
        else TextButton(onClick = { page.revision++ }) { Text("重新载入") }
        return
    }
    val voice = data.optBoolean("voice_online")
    val age = data.optLong("uptime_seconds")
    AdminForm {
        Pane {
            AdminLine("语音服务", if (voice) "在线" else "未收到近期心跳")
            AdminLine("通话成员", if (voice) data.optLong("voice_members").toString() else "—")
            AdminLine("消息在线", data.optLong("messaging_members").toString())
            AdminLine("有效账号", data.optLong("members").toString())
        }
        Pane {
            AdminLine("语音频道", data.optLong("voice_channels").toString())
            AdminLine("文字论坛", data.optLong("forums").toString())
            AdminLine("待处理任务", data.optLong("pending_jobs").toString())
        }
        Pane {
            AdminLine("账号服务", data.text("version"))
            AdminLine("已运行", android.text.format.DateUtils.formatElapsedTime(age))
            AdminLine("媒体存储", if (data.optBoolean("media_configured")) "已配置" else "未配置")
            AdminLine("归属地数据库", data.text("region_version").ifBlank { "—" })
            AdminLine("数据结构版本", data.optLong("schema").toString())
            AdminLine("采样时间", data.dateOf("observed_at"))
        }
    }
}

@Composable
private fun AdminHome(hub: AdminHub) {
    val user = hub.actor
    AdminForm {
        fun allowed(tool: Tool) = tool.bit >= 0 && user.has(tool.bit)
        val groups = listOf(listOf(Tool.Users, Tool.Invites, Tool.Roles, Tool.Rules),
            listOf(Tool.Channels, Tool.Assets, Tool.GroupGifts, Tool.Config, Tool.Releases, Tool.Media), listOf(Tool.Plugins, Tool.Bots), listOf(Tool.Status, Tool.Audit))
        groups.forEach { group ->
            if (group.any(::allowed)) Pane {
                group.filter(::allowed).forEach { item -> AdminLine(item.label) { hub.open(item) } }
            }
        }
        if (!user.has(1) && (user.has(2) || user.has(4) || user.has(6) || user.has(18))) {
            var target by remember { mutableStateOf("") }
            AdminField("成员 ID", target) { target = it }
            Button(onClick = {
                hub.open(Tool.Member, obj("id" to target.toLong(), "nickname" to "成员 #$target"))
            }, enabled = (target.toLongOrNull() ?: 0) > 0) { Text("按 ID 管理") }
        }
    }
}
