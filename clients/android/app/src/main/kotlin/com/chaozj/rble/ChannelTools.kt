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
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import org.json.JSONArray

private val JSONObject.channelName get() = text("nickname").ifEmpty { text("name") }

@Composable
internal fun ChannelTools(hub: AdminHub, state: CallState) {
    val directory = state.directory
    val panel = hub.view
    val listing = panel.row
    val key = listing.text("instance")
    val refresh = {
        if (panel.tool == Tool.Channel) Native.command("channel_profile", "instance" to key)
        else Native.command("admin_directory")
    }
    LaunchedEffect(panel) { refresh() }
    if (directory == null || (panel.tool == Tool.Channel && state.profile?.text("instance") != key)) {
        TextButton(onClick = { refresh() }) { Text("重新载入") }
        return
    }
    val layout = directory.getJSONObject("layout")
    val channels = directory.entries("channels")
    val default = layout.text("default_channel")
    when (panel.tool) {
        Tool.Channel -> state.profile?.optJSONObject("profile")?.let { draft ->
            key(key, draft.optLong("revision")) { EditChannel(hub, listing, draft, default, state.profile.number("icon_upload_id")) }
        }
        Tool.Layout -> LayoutEditor(hub, channels, layout)
        else -> {
            var creating by remember { mutableStateOf<String?>(null) }
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)) {
                item {
                    Pane {
                        AdminLine("排序与默认频道") { hub.open(Tool.Layout) }
                        AdminLine("创建语音频道") { creating = "create_channel" }
                        AdminLine("创建文字论坛") { creating = "create_forum" }
                    }
                }
                items(channels, key = { it.text("instance") }) { item ->
                    val kind = when (item.text("mode")) {
                        "forum" -> "文字论坛"
                        "voice_only" -> "纯语音"
                        else -> "语音与消息"
                    }
                    Pane {
                        AdminLine(item.channelName, kind + if (default == item.text("instance")) " · 默认" else "") {
                            hub.open(Tool.Channel, item)
                        }
                    }
                }
            }
            creating?.let { op ->
                var name by remember { mutableStateOf("") }
                AlertDialog(onDismissRequest = { creating = null },
                    title = { Text(if (op == "create_forum") "创建文字论坛" else "创建语音频道") },
                    text = { AdminField("频道名称", name) { name = it } },
                    confirmButton = { TextButton(onClick = {
                        if (Native.command(op, "name" to name.trim())) creating = null
                    }, enabled = name.isNotBlank()) { Text("创建") } },
                    dismissButton = { TextButton(onClick = { creating = null }) { Text("取消") } })
            }
        }
    }
}

@Composable
private fun EditChannel(hub: AdminHub, channel: JSONObject, profile: JSONObject, default: String, savedIcon: Long?) {
    val key = channel.text("instance")
    var nickname by remember { mutableStateOf(profile.text("nickname")) }
    var avatar by remember { mutableStateOf(profile.text("avatar")) }
    var iconChange by remember { mutableStateOf<Long?>(null) }
    val icon = (iconChange ?: savedIcon)?.takeIf { it > 0 }
    var voiceOnly by remember { mutableStateOf(profile.text("mode") == "voice_only") }
    var announcement by remember { mutableStateOf(profile.text("announcement")) }
    var description by remember { mutableStateOf(profile.text("description")) }
    val forum = profile.text("mode") == "forum"
    AdminForm {
        Heading(channel.text("name"))
        AdminField("昵称", nickname) { nickname = it }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(46.dp).clip(CircleShape), contentAlignment = Alignment.Center) {
                if (icon != null) LocalPicture(PictureKey("channel_icon", icon), Modifier.fillMaxSize(), fill = true)
                else if (avatar.isNotBlank()) ChannelGlyph(avatar) else Glyph(R.drawable.ic_hash)
            }
            if (Calls.current.media) MediaPicker(true, use = PictureUse.Channel, instance = key) { iconChange = it }
            if (icon != null) TextButton(onClick = { iconChange = 0L }, enabled = !MediaFiles.busy) { Text("移除") }
        }
        AdminField("备用图标 · 一个表情", avatar) { avatar = it }
        if (!forum) Option("纯语音", voiceOnly) { voiceOnly = it }
        AdminField("公告", announcement, 6) { announcement = it }
        AdminField("介绍", description, 8) { description = it }
        Button(onClick = {
            val mode = if (forum) "forum" else if (voiceOnly) "voice_only" else "mixed"
            val data = obj("revision" to profile.getLong("revision"), "nickname" to nickname, "avatar" to avatar,
                "announcement" to announcement, "description" to description, "mode" to mode)
            iconChange?.let { data.put("icon_upload_id", it) }
            Native.command("configure_channel", "instance" to key, "profile" to data)
        }, enabled = MediaFiles.picture != PictureUse.Channel) { Text("保存频道") }
        if (channel.rowId != 0L && default != key) TextButton(onClick = {
            hub.ask("归档 " + channel.channelName + " 并从列表移除？") {
                if (Native.command("archive_channel", "instance" to key)) hub.back()
            }
        }) { Text("归档频道", color = colors.error) }
    }
}

internal data class Group(val name: String, val channels: List<String>) {
    fun json() = obj("title" to name.trim(), "channels" to JSONArray(channels))
}

internal fun <T> List<T>.move(index: Int, offset: Int): List<T> = toMutableList().apply {
    if (index in indices && index + offset in indices) add(index + offset, removeAt(index))
}
internal fun List<Group>.relocate(channel: String, target: Int): List<Group> = mapIndexed { i, group ->
    val keys = group.channels - channel
    group.copy(channels = if (i == target) keys + channel else keys)
}

@Composable
private fun MoveButtons(index: Int, count: Int, move: (Int) -> Unit) {
    IconButton(onClick = { move(-1) }, enabled = index > 0) { Glyph(R.drawable.ic_arrow_up, "上移", 18) }
    IconButton(onClick = { move(1) }, enabled = index + 1 < count) { Glyph(R.drawable.ic_arrow_down, "下移", 18) }
}

@Composable
private fun LayoutEditor(hub: AdminHub, channels: List<JSONObject>, layout: JSONObject) {
    val original = remember { layout }
    var groups by remember { mutableStateOf(original.rows("sections") { Group(it.text("title"), it.strings("channels")) }) }
    var default by remember { mutableStateOf(original.text("default_channel")) }
    val byKey = channels.associateBy { it.text("instance") }
    val sections = mapOf("-1" to "未分类") + groups.indices.associate { it.toString() to groups[it].name }
    val ungrouped = byKey.keys - groups.flatMap { it.channels }.toSet()
    AdminForm {
        Choices("默认语音频道", default, mapOf("" to "跟随语音服务器") + channels.filter {
            it.text("mode") != "forum"
        }.associate { it.text("instance") to it.channelName }) { default = it }
        for (i in groups.indices) {
            val group = groups[i]
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) { AdminField("分类", group.name) { name ->
                    groups = groups.toMutableList().apply { set(i, group.copy(name = name)) }
                } }
                MoveButtons(i, groups.size) { groups = groups.move(i, it) }
                IconButton(onClick = { groups = groups.filterIndexed { j, _ -> j != i } }) {
                    Glyph(R.drawable.ic_trash_2, "移除分类", 18, colors.error)
                }
            }
            Pane {
                group.channels.forEachIndexed { pos, key ->
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Box(Modifier.weight(1f)) {
                            Choices(byKey[key]?.channelName.orEmpty(), i.toString(), sections) {
                                if (it != i.toString()) groups = groups.relocate(key, it.toInt())
                            }
                        }
                        MoveButtons(pos, group.channels.size) { step ->
                            groups = groups.toMutableList().apply { set(i, group.copy(channels = group.channels.move(pos, step))) }
                        }
                    }
                }
            }
        }
        TextButton(onClick = { groups = groups + Group("", emptyList()) }, enabled = groups.size < 64) { Text("新建分类") }
        if (ungrouped.isNotEmpty()) Pane {
            ungrouped.forEach { key ->
                Choices(byKey.getValue(key).channelName, "-1", sections, groups.isNotEmpty()) {
                    groups = groups.relocate(key, it.toInt())
                }
            }
        }
        Button(enabled = groups.none { it.name.isBlank() }, onClick = {
            val data = obj("revision" to original.getLong("revision"), "default_channel" to default.takeIf { it.isNotBlank() },
                "sections" to JSONArray(groups.map { it.json() }))
            if (Native.command("layout", "layout" to data)) hub.back()
        }) { Text("保存排版") }
    }
}
