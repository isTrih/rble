package com.chaozj.rble

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.json.JSONObject
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import kotlin.math.roundToInt

private val audiences = linkedMapOf("global" to "全员", "level" to "等级区间", "role" to "角色",
    "group" to "成员组", "platform" to "平台与版本", "user" to "单个成员", "device" to "单个设备")
private val clients = linkedMapOf("windows" to "Windows", "macos" to "macOS", "ios" to "iOS", "android" to "Android")
private val presets = linkedMapOf("" to "继承或高级设置", "default" to "经典", "mint" to "薄荷", "sunset" to "落日")

private fun summary(rule: JSONObject): String {
    val t = rule.getJSONObject("target")
    val label = when (val kind = t.text("kind")) {
        "level" -> "等级 " + t.text("min") + "–" + t.text("max")
        "role" -> "角色 #" + t.text("role")
        "group" -> "成员组 · " + t.ids("members").size + " 人"
        "platform" -> clients[t.text("platform")].orEmpty() + " " + t.text("version")
        "user" -> "成员 #" + t.text("account")
        "device" -> "#" + t.text("account") + " / " + t.text("device_id")
        else -> audiences[kind].orEmpty()
    }
    return label + " · " + rule.optInt("rollout", 10000) / 100.0 + "%"
}

@Composable
private fun TimeChoice(label: String, time: Long?, update: (Long?) -> Unit) {
    val context = LocalContext.current
    val zone = ZoneId.systemDefault()
    Row {
        TextButton(onClick = {
            val old = time?.let { Instant.ofEpochSecond(it).atZone(zone) } ?: ZonedDateTime.now(zone)
            android.app.DatePickerDialog(context, { _, year, month, day ->
                android.app.TimePickerDialog(context, { _, hour, minute ->
                    update(ZonedDateTime.of(year, month + 1, day, hour, minute, 0, 0, zone).toEpochSecond())
                }, old.hour, old.minute, true).show()
            }, old.year, old.monthValue - 1, old.dayOfMonth).show()
        }) { Text(time?.let { label + "  " + date(it) } ?: label) }
        if (time != null) TextButton(onClick = { update(null) }) { Text("清除") }
    }
}

@Composable
internal fun RemoteConfigAdmin(hub: AdminHub) {
    if (!hub.actor.has(14)) return
    var saved by remember { mutableStateOf<JSONObject?>(null) }
    var rules by remember { mutableStateOf(emptyList<JSONObject>()) }
    var dirty by remember { mutableStateOf(false) }
    var editing by remember { mutableStateOf<Int?>(null) }
    var user by remember { mutableStateOf("") }
    var device by remember { mutableStateOf("") }
    var at by remember { mutableStateOf<Long?>(null) }
    var preview by remember { mutableStateOf<JSONObject?>(null) }

    fun reset(data: JSONObject) {
        if (!data.has("revision") || !data.has("rules")) return
        saved = data
        rules = data.entries("rules")
        dirty = false
        preview = null
    }
    fun load() = hub.submit(obj("kind" to "client_config"), pop = false, success = ::reset)
    fun change(value: List<JSONObject>) {
        rules = value
        preview = null
        dirty = true
    }
    DisposableEffect(hub) {
        hub.interceptBack = {
            when {
                editing != null -> editing = null
                dirty -> hub.ask("放弃未发布的草稿？", hub::pop)
                else -> hub.pop()
            }
        }
        onDispose { hub.interceptBack = null }
    }
    LaunchedEffect(Unit) { load() }
    val doc = saved
    if (doc == null) {
        if (!hub.busy) TextButton(onClick = ::load) { Text("重新载入") }
        return
    }
    val index = editing
    if (index != null) {
        EditConfigRule(rules.getOrNull(index), hub.actor.id, { editing = null }) { next ->
            if (rules.indices.any { i -> i != index && rules[i].text("id") == next.text("id") }) {
                Calls.notice("规则标识已存在。")
            } else {
                change(rules.toMutableList().apply { if (index == size) add(next) else set(index, next) })
                editing = null
            }
        }
        return
    }
    val revision = doc.getLong("revision")
    AdminForm {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("当前版本 $revision" + if (dirty) " · 未发布" else "", Modifier.weight(1f).padding(vertical = 12.dp))
            TextButton(onClick = { if (dirty) hub.ask("放弃草稿并重新载入？", ::load) else load() },
                enabled = !hub.busy) { Text("刷新") }
        }
        Pane {
            rules.forEachIndexed { i, r ->
                Row {
                    Box(Modifier.weight(1f)) { AdminLine(r.text("id"), summary(r), !hub.busy) { editing = i } }
                    TextButton(onClick = { change(rules.filterIndexed { j, _ -> j != i }) },
                        enabled = !hub.busy) { Text("移除", color = colors.error) }
                }
            }
            AdminLine("添加规则", enabled = !hub.busy && rules.size < 128) { editing = rules.size }
        }
        Text("预览草稿", style = MaterialTheme.typography.titleMedium)
        if (hub.actor.has(1) && hub.actor.has(2)) {
            var specify by remember { mutableStateOf(false) }
            TextButton(onClick = {
                specify = !specify
                user = ""; device = ""; preview = null
            }, enabled = !hub.busy) { Text(if (specify) "改用本机" else "指定其他设备") }
            if (specify) {
                AdminField("成员 ID", user, enabled = !hub.busy) { user = it; preview = null }
                AdminField("设备 ID", device, enabled = !hub.busy) { device = it; preview = null }
            }
        }
        if (!hub.busy) TimeChoice("模拟时间", at) { at = it; preview = null }
        OutlinedButton(onClick = {
            val body = obj("rules" to JSONArray(rules), "at" to at)
            if (user.isNotBlank() || device.isNotBlank()) {
                val id = user.toLongOrNull()
                if (id == null || device.isBlank()) { Calls.notice("请同时填写成员和设备 ID。"); return@OutlinedButton }
                body.put("account", id).put("device_id", device)
            }
            hub.submit(obj("kind" to "preview_config", "body" to body), pop = false) { preview = it }
        }, enabled = !hub.busy) { Text(if (user.isBlank() && device.isBlank()) "在本机预览" else "预览指定设备") }
        preview?.let { result ->
            val snapshot = result.getJSONObject("snapshot")
            val config = snapshot.getJSONObject("settings")
            Pane {
                AdminLine("命中规则", result.strings("matched").joinToString(" → ").ifEmpty { "内置默认" })
                if (config.text("welcome").isNotEmpty() && config.optJSONObject("features")?.optBoolean("welcome", true) != false) {
                    AdminLine(config.text("welcome"))
                }
                if (snapshot.optBoolean("icon_update_required")) AdminLine("需更新图标库，暂用默认图标。")
                if (!snapshot.isNull("next_change")) AdminLine("下次变化", snapshot.dateOf("next_change"))
                var expanded by remember { mutableStateOf(false) }
                AdminLine("合并结果") { expanded = !expanded }
                if (expanded) Text(config.toString(2), Modifier.padding(14.dp), fontFamily = FontFamily.Monospace)
            }
        }
        Button(onClick = {
            hub.ask("立即向在线设备发布这份草稿？") {
                hub.submit(obj("kind" to "publish_config", "body" to obj("expected_revision" to revision, "rules" to JSONArray(rules))),
                    pop = false, success = ::reset)
            }
        }, enabled = dirty && !hub.busy) { Text("发布配置") }
        if (revision > 0) {
            Text("发布历史", style = MaterialTheme.typography.titleMedium)
            Pane {
                (doc.entries("history") + obj("revision" to 0)).forEach { row ->
                    val number = row.getLong("revision")
                    if (number < revision) AdminLine(if (number == 0L) "恢复内置默认" else "恢复版本 $number",
                        if (number == 0L) "" else row.dateOf("published_at"), !hub.busy) {
                        hub.ask("放弃草稿并将版本 $number 作为新版本发布？") {
                            hub.submit(obj("kind" to "restore_config", "expected_revision" to revision, "revision" to number),
                                pop = false, success = ::reset)
                        }
                    }
                }
            }
        }
    }
}

private class RuleDraft(row: JSONObject?, user: Long) {
    private val target = row?.optJSONObject("target") ?: JSONObject()
    private val settings = row?.optJSONObject("settings") ?: JSONObject()
    var id by mutableStateOf(row?.text("id").orEmpty())
    var priority by mutableStateOf((row?.optInt("priority") ?: 0).toString())
    var rollout by mutableStateOf(((row?.optInt("rollout", 10000) ?: 10000) / 100.0).toString())
    var start by mutableStateOf(row?.number("starts_at"))
    var end by mutableStateOf(row?.number("ends_at"))
    var kind by mutableStateOf(target.text("kind").ifBlank { "global" })
    var low by mutableStateOf(target.text("min").ifBlank { "1" })
    var high by mutableStateOf(target.text("max").ifBlank { "99" })
    var role by mutableStateOf(target.text("role"))
    var members by mutableStateOf(target.ids("members").joinToString(", "))
    var platform by mutableStateOf(target.text("platform").ifBlank { "android" })
    var version by mutableStateOf(target.text("version"))
    var account by mutableStateOf(target.text("account").ifBlank { user.toString() })
    var device by mutableStateOf(target.text("device_id"))
    var welcome by mutableStateOf(settings.text("welcome"))
    var accent by mutableStateOf(settings.optJSONObject("colors")?.text("accent").orEmpty())
    var tint by mutableStateOf(settings.optJSONObject("colors")?.text("tint").orEmpty())
    var font by mutableStateOf(settings.text("font"))
    var preset by mutableStateOf(settings.optJSONObject("icon")?.let { icon ->
        val key = icon.text("preset_icon_id")
        key.takeIf { it in presets && icon.length() == 2 && icon.optInt("min_icon_pack_version") == (if (it == "default") 1 else 2) }
    }.orEmpty())
    var extra by mutableStateOf(JSONObject(settings.toString()).apply {
        if (preset.isNotEmpty()) remove("icon")
        // An explicit empty welcome suppresses a lower-priority banner.
        if (welcome.isNotEmpty()) remove("welcome")
        if (!isNull("font")) remove("font")
        optJSONObject("colors")?.let { colors ->
            for (key in listOf("accent", "tint")) if (!colors.isNull(key)) colors.remove(key)
            if (colors.length() == 0) remove("colors")
        }
    }.toString(2))

    fun build(): JSONObject? = runCatching {
        val percent = rollout.toDouble()
        require(id.isNotBlank() && percent in 0.0..100.0 && (start ?: 0) < (end ?: Long.MAX_VALUE))
        val who = obj("kind" to kind)
        when (kind) {
            "level" -> {
                require(low.toLong() in 0..high.toLong())
                who.put("min", low.toLong()).put("max", high.toLong())
            }
            "role" -> who.put("role", role.toLong())
            "group" -> {
                val list = members.trim().split(Regex("[,，\\s]+")).map { it.toLong() }
                require(list.distinct().size == list.size)
                who.put("members", JSONArray(list))
            }
            "platform" -> who.put("platform", platform).put("version", version.ifBlank { null })
            "user", "device" -> {
                who.put("account", account.toLong())
                if (kind == "device") { require(device.isNotBlank()); who.put("device_id", device) }
            }
        }
        val values = JSONObject(extra)
        if (welcome.isNotEmpty()) values.put("welcome", welcome)
        if (font.isNotEmpty()) values.put("font", font)
        if (accent.isNotBlank() || tint.isNotBlank()) {
            val colors = values.optJSONObject("colors") ?: JSONObject()
            if (accent.isNotBlank()) colors.put("accent", accent)
            if (tint.isNotBlank()) colors.put("tint", tint)
            values.put("colors", colors)
        }
        if (preset.isNotBlank()) values.put("icon", obj("preset_icon_id" to preset, "min_icon_pack_version" to if (preset == "default") 1 else 2))
        obj("id" to id, "priority" to priority.toShort().toInt(), "rollout" to (percent * 100).roundToInt(),
            "target" to who, "settings" to values, "starts_at" to start, "ends_at" to end)
    }.getOrNull()
}

@Composable
private fun EditConfigRule(original: JSONObject?, user: Long, close: () -> Unit, save: (JSONObject) -> Unit) {
    val form = remember { RuleDraft(original, user) }
    var expanded by remember { mutableStateOf(false) }
    AdminForm {
        Text(if (original == null) "添加规则" else "编辑规则", style = MaterialTheme.typography.titleMedium)
        AdminField("规则标识，如 weekend", form.id) { form.id = it }
        AdminField("层内优先级", form.priority) { form.priority = it }
        AdminField("灰度比例 (%)", form.rollout) { form.rollout = it }
        Choices("生效对象", form.kind, audiences) { form.kind = it }
        when (form.kind) {
            "level" -> {
                AdminField("最低等级", form.low) { form.low = it }
                AdminField("最高等级", form.high) { form.high = it }
            }
            "role" -> AdminField("角色 ID", form.role) { form.role = it }
            "group" -> AdminField("成员 ID，用逗号分隔", form.members, 4) { form.members = it }
            "platform" -> {
                Choices("客户端", form.platform, clients) { form.platform = it }
                AdminField("版本范围，如 >=0.1.0, <1.0.0", form.version) { form.version = it }
            }
            "user", "device" -> {
                AdminField("成员 ID", form.account) { form.account = it }
                if (form.kind == "device") AdminField("设备 ID", form.device) { form.device = it }
            }
        }
        TimeChoice("定时开始", form.start) { form.start = it }
        TimeChoice("定时结束", form.end) { form.end = it }
        AdminField("欢迎语", form.welcome) { form.welcome = it }
        AdminField("主题色，如 #4050C0", form.accent) { form.accent = it }
        AdminField("浅色底，如 #E7E9FF", form.tint) { form.tint = it }
        Choices("字体", form.font, mapOf("" to "继承", "system" to "系统", "rounded" to "圆体", "mono" to "等宽")) { form.font = it }
        Choices("应用图标", form.preset, presets) { form.preset = it }
        AdminLine("高级设置 · JSON") { expanded = !expanded }
        if (expanded) AdminField("扩展设置", form.extra, 12) { form.extra = it }
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            TextButton(onClick = close) { Text("取消") }
            Button(onClick = {
                val next = form.build()
                if (next == null) Calls.notice("请检查规则标识、生效范围、优先级、灰度和扩展设置。")
                else save(next)
            }) { Text("存入草稿") }
        }
    }
}
