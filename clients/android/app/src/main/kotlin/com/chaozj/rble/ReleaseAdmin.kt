package com.chaozj.rble

import android.text.format.Formatter
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import java.text.NumberFormat

private val tracks = linkedMapOf("preview" to "预览版", "beta" to "测试版", "stable" to "正式版")

@Composable
internal fun ReleaseAdmin(hub: AdminHub) {
    var channel by remember { mutableStateOf("preview") }
    var catalog by remember { mutableStateOf<JSONObject?>(null) }
    var preview by remember { mutableStateOf<JSONObject?>(null) }
    var expanded by remember(channel, preview) { mutableStateOf(false) }
    fun load() {
        preview = null
        hub.submit(obj("kind" to "releases"), pop = false) { catalog = it }
    }
    LaunchedEffect(Unit) { load() }
    val active = preview ?: catalog?.entries("items")?.firstOrNull { it.optJSONObject("manifest")?.text("channel") == channel }
    AdminForm {
        Pane {
            Choices("更新通道", channel, tracks, !hub.busy) { channel = it; preview = null }
            if (preview == null && !hub.busy && catalog != null) {
                if (active != null) AdminLine("上次通知 · #"+active.optLong("revision"), active.dateOf("published_at"))
                else AdminLine("本社区还没有通知过这个通道。")
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            OutlinedButton(enabled = !hub.busy, onClick = {
                preview = null
                hub.submit(obj("kind" to "preview_release", "channel" to channel), pop = false) {
                    if (it.optJSONObject("manifest")?.text("channel") == channel) preview = it
                }
            }) { Text("核验并预览") }
            TextButton(enabled = !hub.busy, onClick = ::load) { Text("刷新") }
        }
        preview?.let { checked ->
            if (checked.optBoolean("changed")) {
                Button(enabled = !hub.busy, onClick = {
                    hub.ask("通知成员检查更新？通话不会中断。") {
                        hub.submit(obj("kind" to "announce_release", "channel" to channel, "digest" to checked.text("digest"),
                            "expected_revision" to checked.optLong("expected_revision")), pop = false) {
                            preview = null
                            catalog = it
                        }
                    }
                }) { Text("通知检查更新") }
            } else Small("已通知当前版本")
        }
        active?.optJSONObject("manifest")?.let { signed ->
            Pane {
                AdminLine("签名清单", signed.dateOf("issued") + " 至 " + signed.dateOf("expires"))
                AdminLine("Ed25519 与 SHA-256") { expanded = !expanded }
                if (expanded) Text(active.text("signature")+"\n\n"+active.text("digest"), Modifier.padding(16.dp),
                    fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
            }
            signed.entries("packages").forEach { PackageDetails(it) }
        }
        val history = catalog?.entries("history").orEmpty()
        if (history.isNotEmpty()) {
            Text("通知记录", style = MaterialTheme.typography.titleMedium)
            Pane {
                history.forEach {
                    AdminLine("#"+it.optLong("revision")+" · "+tracks[it.text("channel")], it.dateOf("published_at"))
                }
            }
        }
    }
}

@Composable
private fun PackageDetails(row: JSONObject) {
    val policy = row.optJSONObject("policy") ?: return
    val full = row.optJSONObject("full") ?: return
    val context = LocalContext.current
    fun size(file: JSONObject?) = Formatter.formatShortFileSize(context, file?.optLong("size") ?: 0)
    val percent = NumberFormat.getPercentInstance().apply { maximumFractionDigits = 2 }.format(policy.optDouble("rollout_bps") / 10000)
    var detail by remember(row) { mutableStateOf(false) }
    Pane {
        AdminLine(row.text("platform"), row.text("version")+" ("+row.optLong("build")+")")
        AdminLine("最低构建 "+policy.optLong("minimum_build")+" · 图标库 "+policy.optLong("icon_pack_version"),
            policy.dateOf("starts_at")+" · 灰度 "+percent)
        AdminLine("完整包 · "+size(full), full.text("file"))
        row.entries("deltas").forEach {
            AdminLine("从 #"+it.optLong("from_build")+" 升级", size(it.optJSONObject("patch")))
        }
        AdminLine("文件与摘要") { detail = !detail }
        if (detail) Text(row.toString(2), Modifier.padding(16.dp), fontFamily = FontFamily.Monospace,
            style = MaterialTheme.typography.bodySmall)
    }
}
