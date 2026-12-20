package com.chaozj.rble

import android.content.ContentResolver
import android.net.Uri
import android.util.Base64
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.InputStream
import java.security.MessageDigest

private val groups = linkedMapOf("channels" to "授权频道", "events" to "订阅事件", "capabilities" to "能力", "hooks" to "同步钩子")
private fun JSONObject.stateLabel(plugin: Boolean): String = when {
    !plugin -> if (optLong("expires_at") > System.currentTimeMillis() / 1000) "有效" else "已过期"
    !optBoolean("enabled") -> "已停用"
    optJSONObject("status")?.optBoolean("tripped") == true -> "已熔断"
    else -> "运行中"
}

private class GuestFile(val module: String, val hash: String)

// InputStream.readNBytes is missing before API 33. Bound even providers
// that cannot tell us the length, including a one-byte overflow check.
internal fun readGuestModule(input: InputStream): ByteArray? {
    val bytes = ByteArray(1024 * 1024 + 1)
    var used = 0
    while (used < bytes.size) {
        val n = input.read(bytes, used, bytes.size - used)
        if (n < 0) break
        if (n == 0) return null
        used += n
    }
    if (used !in 8 until bytes.size || !bytes.copyOf(8).contentEquals(byteArrayOf(0,97,115,109,1,0,0,0))) return null
    return bytes.copyOf(used)
}

private suspend fun loadGuest(resolver: ContentResolver, uri: Uri) = withContext(Dispatchers.IO) {
    val bytes = resolver.openInputStream(uri)?.use(::readGuestModule) ?: return@withContext null
    val digest = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
    GuestFile(Base64.encodeToString(bytes, Base64.NO_WRAP), digest)
}

@Composable
internal fun ExtensionsAdmin(hub: AdminHub, plugin: Boolean) {
    if (!hub.actor.has(if (plugin) 16 else 17)) return
    var inventory by remember { mutableStateOf<JSONObject?>(null) }
    var editing by remember { mutableStateOf<JSONObject?>(null) }
    val page = hub.page
    LaunchedEffect(page.revision) {
        page.loading = true
        inventory = AdminRequests.send(obj("kind" to "extensions", "plugins" to plugin))
        page.loading = false
    }
    val data = inventory
    val current = editing
    if (page.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
    if (data == null) {
        if (!page.loading) TextButton(onClick = { page.revision++ }) { Text("重新载入") }
        return
    }
    if (current != null) {
        DisposableEffect(hub) {
            hub.interceptBack = { editing = null }
            onDispose { hub.interceptBack = null }
        }
        ExtensionEditor(hub, plugin, data.getJSONObject("options"), current) { editing = null }
        return
    }
    AdminForm {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Button(onClick = { editing = JSONObject() }) { Text(if (plugin) "安装插件" else "新建机器人") }
            TextButton(onClick = { page.revision++ }, enabled = !page.loading) { Text("刷新") }
        }
        Pane {
            data.entries("items").forEach { item ->
                val info = if (plugin) {
                    "v" + item.getJSONObject("manifest").text("version") + " · " + item.getJSONObject("status").optLong("calls") + " 次调用"
                } else item.dateOf("expires_at") + " 到期"
                AdminLine(item.text("name"), item.stateLabel(plugin) + " · " + info) { editing = item }
            }
            if (data.entries("items").isEmpty()) AdminLine("暂无记录")
        }
    }
}

private fun parseIDs(raw: String): JSONArray? {
    val ids = JSONArray()
    for (part in raw.split(',', '，', ' ', '\n').filter { it.isNotBlank() }) {
        ids.put(part.trim().toLongOrNull()?.takeIf { it > 0 } ?: return null)
    }
    return ids
}

@Composable
private fun ExtensionEditor(hub: AdminHub, plugin: Boolean, options: JSONObject, item: JSONObject, close: () -> Unit) {
    val installed = item.has("id")
    val editable = !installed || (plugin && item.optLong("sponsor") == hub.actor.id)
    val manifest = item.optJSONObject("manifest") ?: JSONObject()
    var name by remember { mutableStateOf(item.text("name")) }
    var version by remember { mutableStateOf(manifest.text("version").ifEmpty { "1.0.0" }) }
    var days by remember { mutableStateOf("30") }
    var config by remember { mutableStateOf(manifest.formatted("config")) }
    var roles by remember { mutableStateOf(manifest.ids("roles").joinToString(", ")) }
    var cosmetics by remember { mutableStateOf(manifest.ids("cosmetics").joinToString(", ")) }
    val selected = remember {
        mutableStateMapOf<String,Set<String>>().apply {
            groups.keys.forEach { key ->
                val source = if (key == "hooks") manifest else item.optJSONObject("scope")
                put(key, source?.strings(key).orEmpty().toSet())
            }
        }
    }
    var file by remember { mutableStateOf<GuestFile?>(null) }
    var reading by remember { mutableStateOf(false) }
    val digest = file?.hash ?: manifest.text("sha256")
    val scope = rememberCoroutineScope()
    val resolver = LocalContext.current.contentResolver
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) scope.launch {
            reading = true
            try {
                file = runCatching { loadGuest(resolver, uri) }.getOrNull()
                if (file == null) Calls.notice("请选择不超过 1 MiB 的 WASM 模块。")
            } finally { reading = false }
        }
    }

    fun run(title: String, op: JSONObject) {
        hub.ask(title) { hub.submit(op, false) { close() } }
    }
    fun change(action: String, title: String) = run(title + " “" + name + "”？",
        obj("kind" to "plugin", "action" to action, "id" to item.rowId, "revision" to item.optLong("revision")))
    fun review() {
        val grant = JSONObject()
        val summary = groups.keys.mapNotNull { group ->
            val keys = selected[group].orEmpty()
            if (group != "hooks") grant.put(group, JSONArray(keys.sorted()))
            options.entries(group).filter { it.text("key") in keys }.joinToString("、") { it.text("label") }.ifEmpty { null }
        }.joinToString("\n")
        if (name.isBlank()) return Calls.notice("请填写名称。")
        if (!plugin) {
            val valid = days.toIntOrNull()?.takeIf { it in 1..365 } ?: return Calls.notice("有效期为 1 到 365 天。")
            if (installed) {
                run("轮换后旧令牌立即失效，现有连接会断开。", obj("kind" to "rotate_bot", "id" to item.rowId,
                    "revision" to item.optLong("revision"), "valid_days" to valid))
            } else {
                run("生成令牌？\n"+summary, obj("kind" to "create_bot", "body" to obj("name" to name.trim(), "scope" to grant, "valid_days" to valid)))
            }
            return
        }
        if (digest.isEmpty()) return Calls.notice("请选择 WASM 文件。")
        val settings = config.asObject() ?: return Calls.notice("请检查配置 JSON。")
        val roleIDs = parseIDs(roles) ?: return Calls.notice("请检查角色 ID。")
        val cosmeticIDs = parseIDs(cosmetics) ?: return Calls.notice("请检查装扮 ID。")
        val descriptor = obj("abi" to 1, "scope" to grant, "version" to version.trim(), "sha256" to digest,
            "hooks" to JSONArray(selected["hooks"].orEmpty().sorted()), "roles" to roleIDs, "cosmetics" to cosmeticIDs, "config" to settings)
        val body = obj("name" to name.trim(), "manifest" to descriptor, "module" to file?.module, "revision" to item.optLong("revision"))
        run("确认授权并启用？\n"+summary, obj("kind" to "save_plugin", "id" to item.number("id"), "body" to body))
    }

    AdminForm {
        AdminField("名称", name, enabled = !installed) { name = it }
        if (!plugin) AdminField("新令牌有效天数", days) { days = it }
        if (installed) Pane {
            AdminLine(item.stateLabel(plugin), "修订 " + item.optLong("revision") + " · 最后访问 " + item.dateOf("last_used"))
            if (plugin) {
                val status = item.getJSONObject("status")
                AdminLine("调用次数 " + status.optLong("calls"),
                    "最近 " + status.optLong("last_us") + " µs · " + status.optLong("last_fuel") + " Fuel")
                item.entries("errors").forEach { e -> AdminLine(e.text("code"), e.dateOf("at")) }
            } else AdminLine("到期时间", item.dateOf("expires_at"))
        }
        groups.forEach { (group, title) ->
            val choices = options.entries(group).associate { it.text("key") to it.text("label") }
            val picked = selected[group].orEmpty()
            if (choices.isNotEmpty() || picked.isNotEmpty()) {
                var expanded by remember(group) { mutableStateOf(false) }
                Pane {
                    AdminLine(title, "已选 " + picked.size + " 项") { expanded = !expanded }
                    if (expanded) (choices.keys + picked).filter { editable || it in picked }.forEach { key ->
                        val active = key in picked
                        val toggle = { selected[group] = if (active) picked - key else picked + key }
                        Row(Modifier.fillMaxWidth().clickable(enabled = editable) { toggle() }.padding(horizontal = 10.dp),
                            verticalAlignment = Alignment.CenterVertically) {
                            Checkbox(active, { toggle() }, enabled = editable)
                            Text(choices[key] ?: ("已失效 · " + key))
                        }
                    }
                }
            }
        }
        if (plugin) {
            AdminField("版本号", version, enabled = editable) { version = it }
            if (editable) OutlinedButton(onClick = { picker.launch(arrayOf("*/*")) }, enabled = !reading) {
                Text(if (installed) "替换 WASM 文件（可选）" else "选择 WASM 文件，最大 1 MiB")
            }
            if (reading) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (digest.isNotEmpty()) Text("SHA-256 · " + digest, style = MaterialTheme.typography.bodySmall)
            if ("roles" in selected["capabilities"].orEmpty()) AdminField("角色 ID，用逗号分隔", roles, enabled = editable) { roles = it }
            if ("cosmetics" in selected["capabilities"].orEmpty()) AdminField("装扮 ID，用逗号分隔", cosmetics, enabled = editable) { cosmetics = it }
            AdminField("配置 JSON · 勿填密钥", config, 8, editable) { config = it }
        }
        if (editable || !plugin) Button(onClick = ::review, enabled = !hub.busy && !reading) {
            Text(if (plugin) "保存并启用" else if (installed) "轮换令牌" else "生成令牌")
        }
        if (installed && plugin) {
            if (item.optBoolean("enabled")) {
                OutlinedButton(onClick = { change("reload", "热重载") }) { Text("热重载") }
                OutlinedButton(onClick = { change("disable", "停用") }) { Text("停用") }
            } else OutlinedButton(onClick = { change("enable", "启用") }) { Text("启用") }
            TextButton(onClick = { change("uninstall", "卸载并清空插件存储") }) { Text("卸载", color = colors.error) }
        } else if (installed) {
            TextButton(onClick = { run("永久撤销此机器人？", obj("kind" to "revoke_bot", "id" to item.rowId)) }) {
                Text("撤销机器人", color = colors.error)
            }
        }
    }
}
