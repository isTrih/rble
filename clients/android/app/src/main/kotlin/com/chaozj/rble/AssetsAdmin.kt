package com.chaozj.rble

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.ui.platform.LocalContext
import androidx.compose.foundation.clickable
import androidx.compose.foundation.background
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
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

internal val categories = linkedMapOf("badge" to "徽章", "title" to "头衔", "avatar" to "头像",
    "avatar_frame" to "头像框", "chat_bubble" to "聊天气泡", "profile_background" to "资料卡边框", "ui_background" to "界面背景")

@Composable
internal fun MemberGrants(hub: AdminHub) {
    val catalog = remember { AdminList("catalog") }
    val granted = hub.page
    var days by remember { mutableStateOf("") }
    LaunchedEffect(catalog.revision) { catalog.load() }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(14.dp),
        verticalArrangement = Arrangement.spacedBy(9.dp)) {
        item { Small("已持有") }
        items(granted.rows, key = { "grant" + it.rowId }) { item ->
            Pane {
                val expiry = if (item.isNull("expires_at")) "长期有效" else item.dateOf("expires_at")
                if (item.optBoolean("role_bound")) AdminLine(item.text("name"), "随组发放 · $expiry")
                else AdminLine(item.text("name"), expiry) {
                    hub.ask("回收并立即卸下 " + item.text("name") + "？") {
                        hub.submit(obj("kind" to "revoke_grant", "id" to item.rowId), false)
                    }
                }
            }
        }
        item { AdminFooter(granted) }
        item { Small("可发放") }
        item { AdminField("有效天数，留空长期有效", days) { days = it } }
        items(catalog.rows, key = { "catalog" + it.rowId }) { row ->
            Pane {
                AdminLine(row.text("name"), categories[row.text("kind")].orEmpty(),
                    days.isBlank() || (days.toIntOrNull() ?: 0) in 1..36500) {
                    hub.ask("向 " + hub.row.text("nickname") + " 发放 " + row.text("name") + "？") {
                        val expires = days.toLongOrNull()?.let { System.currentTimeMillis() / 1000 + it * 86400 }
                        hub.submit(obj("kind" to "grant", "user" to hub.row.rowId, "cosmetic_id" to row.rowId,
                            "expires_at" to expires), false)
                    }
                }
            }
        }
        item { AdminFooter(catalog) }
    }
}

private fun template(kind: String) = when (kind) {
    "title" -> """{"text":"","color":"#394CC2"}"""
    "chat_bubble" -> """{"text_color":"#1E2233","link_color":"#394CC2","insets":[12,12,12,12],"padding":[8,12,8,12]}"""
    else -> "{}"
}

@Composable
private fun TitleColor(label: String, value: String, palette: List<String>, change: (String) -> Unit) {
    AdminField("$label · #RRGGBB 或 #RRGGBBAA", value) { change(it.trim()) }
    FlowRow(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        for (hex in palette) {
            Box(Modifier.size(44.dp).semantics { contentDescription = "$label $hex" }
                .clickable { change(hex) }.padding(9.dp).background(checkNotNull(hex.titleInk()), CircleShape))
        }
        TextButton(onClick = { change("") }) { Text("默认") }
    }
}

@Composable
internal fun EditAsset(hub: AdminHub) {
    val original = hub.row
    val asset = remember { original.optJSONObject("asset") ?: JSONObject() }
    var kind by remember { mutableStateOf(original.text("kind").ifEmpty { "badge" }) }
    var name by remember { mutableStateOf(original.text("name")) }
    var description by remember { mutableStateOf(original.text("description")) }
    var order by remember { mutableStateOf(original.optInt("sort_order").toString()) }
    var active by remember { mutableStateOf(original.optBoolean("active", true)) }
    var base by remember { mutableStateOf(asset.text("static_key")) }
    var format by remember { mutableStateOf(asset.text("static_format").ifEmpty { "webp" }) }
    var animation by remember { mutableStateOf(asset.text("animated_key")) }
    var motion by remember { mutableStateOf(asset.text("animated_format").ifEmpty { "rive" }) }
    var width by remember { mutableStateOf(asset.optInt("width", 128).toString()) }
    var height by remember { mutableStateOf(asset.optInt("height", 128).toString()) }
    var style by remember { mutableStateOf(original.formatted("style")) }
    var titleMode by remember {
        mutableStateOf(when {
            base.isBlank() -> "text"
            style.asObject()?.text("text").isNullOrBlank() -> "image"
            else -> "overlay"
        })
    }
    val needsImage = kind != "title" || titleMode != "text"
    val pictureOnly = kind == "title" && titleMode == "image"
    val options = remember(style) { style.asObject() }
    val frame = remember(options) { FrameOutsets.read(options) }
    fun changeFrame(next: FrameOutsets) {
        style.asObject()?.let { style = next.put(it).toString(2) }
    }
    val title = options?.text("text").orEmpty()
    val color = options?.text("text_color").orEmpty().ifBlank { options?.text("color").orEmpty() }
    val background = options?.text("background_color").orEmpty()
    val emblem = Emblem(null, if (pictureOnly) name else title, color.titleInk(), pictureOnly, background.titleInk())
    var render by remember { mutableStateOf(asset.formatted("render")) }
    val opacity = remember(render) { (render.asObject()?.optDouble("opacity", 1.0) ?: 1.0).toFloat().coerceIn(0f, 1f) }
    var preview by remember { mutableStateOf(false) }
    var manual by remember { mutableStateOf(false) }
    var thumbnail by remember { mutableStateOf<String?>(null) }
    var thumbnailKey by remember { mutableStateOf("") }
    val edges = remember(style) {
        style.asObject()?.optJSONArray("insets")?.takeIf { it.length() == 4 }?.let { values ->
            List(4) { values.optInt(it, -1) }.takeIf { result -> result.all { it in 0..8191 } }
        }
    }
    val regions = FixedRegions.read(options?.optJSONObject("fixed_regions")) ?: FixedRegions()
    fun setRegions(value: FixedRegions) {
        style.asObject()?.let { style = it.put("fixed_regions", value.json()).toString(2) }
    }
    fun updateCuts(values: List<Int>, w: Int, h: Int) {
        val valid = regions.copy(edges = regions.edges.mapIndexed { i, edge -> edge?.takeIf { regions.fits(values, w, h, i) } })
        style.asObject()?.let { style = it.put("insets", JSONArray(values)).put("fixed_regions", valid.json()).toString(2) }
    }
    fun fitArtwork() {
        if (kind != "chat_bubble" && kind != "profile_background") return
        val metadata = style.asObject() ?: return
        val values = metadata.optJSONArray("insets")?.takeIf { it.length() == 4 } ?: return
        val old = List(4) { values.optInt(it, -1) }
        if (old.any { it !in 0..8191 }) return
        val w = width.toIntOrNull()?.takeIf { it in 1..8192 } ?: return
        val h = height.toIntOrNull()?.takeIf { it in 1..8192 } ?: return
        updateCuts(old.fitGuides(w, h), w, h)
        if (kind == "chat_bubble") style.asObject()?.let { style = it.put("text_box", BubbleGuide.centered(w, h).json()).toString(2) }
    }
    val resolver = LocalContext.current.contentResolver
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null || Calls.current.account?.id != hub.actor.id) return@rememberLauncherForActivityResult
        MediaFiles.select(false, false, cosmetic = { uploaded ->
            val item = uploaded.getJSONObject("asset")
            base = item.getString("static_key")
            width = item.getInt("width").toString()
            height = item.getInt("height").toString()
            fitArtwork()
            format = item.getString("static_format")
            animation = item.text("animated_key")
            motion = item.text("animated_format").ifBlank { "animated_webp" }
            val props = render.asObject() ?: JSONObject()
            props.put("looping", animation.isNotEmpty())
            props.put("duration_ms", item.getJSONObject("render").number("duration_ms"))
            render = props.toString(2)
            thumbnailKey = base
            thumbnail = uploaded.text("preview").takeIf { it.startsWith('/') }
            preview = false
        }) { resolver.openInputStream(uri) }
    }
    DisposableEffect(Unit) {
        onDispose { if (MediaFiles.importingArt) MediaFiles.cancel() }
    }
    fun payload(): JSONObject? {
        val metadata = style.asObject() ?: return null
        if (kind == "profile_background") frame.put(metadata)
        if (pictureOnly) listOf("text", "text_color", "color", "background_color", "gradient").forEach(metadata::remove)
        val body = obj("name" to name, "kind" to kind, "active" to active, "description" to description,
            "sort_order" to (order.toIntOrNull() ?: return null), "style" to metadata)
        if (!needsImage) return body
        if (kind == "chat_bubble" && (edges == null || edges[1] + edges[3] >= (width.toIntOrNull() ?: 0) ||
            edges[0] + edges[2] >= (height.toIntOrNull() ?: 0))) return null
        val still = obj("static_key" to base.trim(), "static_format" to format,
            "width" to (width.toIntOrNull() ?: return null), "height" to (height.toIntOrNull() ?: return null),
            "render" to (render.asObject() ?: return null))
        if (animation.isNotBlank()) still.put("animated_key", animation.trim()).put("animated_format", motion)
        return body.put("asset", still)
    }
    AdminForm {
        Choices("类型", kind, categories, !original.has("id") && !MediaFiles.importingArt) {
            kind = it
            style = template(it)
            fitArtwork()
            titleMode = if (base.isBlank()) "text" else "image"
        }
        AdminField("名称", name) { name = it }
        if (kind == "title") {
            Choices("头衔样式", titleMode, linkedMapOf("text" to "文字", "image" to "纯图片",
                "overlay" to "图片和文字"), !MediaFiles.importingArt) { titleMode = it }
            if (!pictureOnly) {
                fun update(key: String, value: String) {
                    val next = style.asObject() ?: return
                    if (key == "color") next.remove("text_color")
                    if (value.isBlank()) next.remove(key) else next.put(key, value)
                    style = next.toString(2)
                }
                AdminField("头衔文字", title) { update("text", it) }
                TitleColor("文字颜色", color, listOf("#394CC2", "#007967", "#A04007", "#AD3457", "#8343AE", "#FFFFFF")) {
                    update("color", it)
                }
                TitleColor("背景颜色", background, listOf("#EDEEFE", "#D4F3EC", "#FFE7C5", "#FFE1ED", "#F3E6FF", "#37475E")) {
                    update("background_color", it)
                }
                if (!needsImage && title.isNotBlank()) TitlePlate(emblem, 220.dp)
            }
        }
        AdminField("说明", description, 4) { description = it }
        AdminField("排序", order) { order = it }
        Option("上架", active) { active = it }
        if (needsImage && Calls.current.media) {
            val local = thumbnail.takeIf { base == thumbnailKey }
            val existing = if (local == null && original.optBoolean("active") && base == asset.text("static_key"))
                decoration(original.decorationKey())?.base?.path else null
            val path = local ?: existing
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                if (path != null) ThemeArtwork(path, Modifier.size(46.dp), cover = false, contain = true)
                if (MediaFiles.importingArt) {
                    CircularProgressIndicator(Modifier.size(20.dp))
                    TextButton(onClick = MediaFiles::cancel) { Text("取消上传") }
                } else {
                    OutlinedButton(enabled = !MediaFiles.busy && !hub.busy, onClick = {
                        // DocumentsProvider may classify .awebp as generic binary.
                        // The Rust importer validates the actual image bytes.
                        picker.launch(arrayOf("*/*"))
                    }) { Text(if (base.isBlank()) "选择图片" else "更换图片") }
                }
                if (base.isNotBlank()) Small("$width × $height · " + if (animation.isEmpty()) format.uppercase() else "动效")
            }
            if (base.isBlank()) Small("支持 PNG、JPEG、WebP 和 .awebp，动图自动生成静态首帧。")
            val w = width.toIntOrNull() ?: 0
            val h = height.toIntOrNull() ?: 0
            if (path != null && w in 1..8192 && h in 1..8192 && kind == "title") {
                TitlePlate(emblem, 220.dp, Artwork(path, w, h, null, 1f, 0f, 0f, opacity, false))
            }
            if (kind == "profile_background" && path != null && w in 1..8192 && h in 1..8192) {
                TitleColor("昵称颜色", color, listOf("#1E2233", "#FFFFFF", "#394CC2", "#007967", "#A04007", "#AD3457")) { ink ->
                    val next = style.asObject() ?: return@TitleColor
                    next.remove("color")
                    if (ink.isBlank()) next.remove("text_color") else next.put("text_color", ink)
                    style = next.toString(2)
                }
                val cuts = edges?.fitGuides(w, h) ?: List(4) { minOf(w, h) / 8 }
                SliceEditor(path, w, h, cuts, ink = color.titleInk(), opacity = opacity, frame = true,
                    regions = regions, changeRegions = ::setRegions) { updateCuts(it, w, h) }
                Small("边框外扩 · 拖动预览边缘，或用 ± 微调 1 dp")
                FrameControls(frame, ::changeFrame)
                Box(Modifier.widthIn(max = (316 + frame.left + frame.right).dp).fillMaxWidth()) {
                    Surface(Modifier.framePadding(frame), shape = androidx.compose.foundation.shape.RoundedCornerShape(18.dp)) {
                        Column {
                            ProfileBanner(Calls.current.account?.cover)
                            Text(Calls.current.account?.nickname.orEmpty(), Modifier.padding(16.dp),
                                fontWeight = FontWeight.Bold, color = color.titleInk() ?: colors.onSurface)
                            Small("成员等级   Lv.${Calls.current.account?.level ?: 1}", Modifier.padding(16.dp))
                        }
                    }
                    ThemeArtwork(path, Modifier.matchParentSize(), cover = false, alpha = opacity, insets = cuts,
                        sourceWidth = w, sourceHeight = h, bubbleScale = 0f, regions = regions, frameOutsets = frame)
                    FrameHandles(frame, ::changeFrame)
                }
            }
            if (kind == "profile_background" && (path == null || w !in 1..8192 || h !in 1..8192)) {
                Small("边框外扩 · dp")
                FrameControls(frame, ::changeFrame)
            }
            if (kind == "chat_bubble" && path != null && edges != null && w in 1..8192 && h in 1..8192) {
                val padding = options?.optJSONArray("padding")?.takeIf { it.length() == 4 }?.let { a ->
                    List(4) { a.optInt(it, 0).coerceIn(0, 32) }
                } ?: listOf(8, 12, 8, 12)
                val guide = BubbleGuide.read(options?.optJSONObject("text_box"), w, h)
                val palette = listOf("#1E2233", "#FFFFFF", "#394CC2", "#007967", "#A04007", "#AD3457", "#8343AE")
                val link = options?.text("link_color").orEmpty()
                fun update(field: String, value: Any) {
                    style.asObject()?.let { style = it.put(field, value).toString(2) }
                }
                TitleColor("文字颜色", color, palette) { update("text_color", it) }
                TitleColor("链接颜色", link, palette) { update("link_color", it) }
                SliceEditor(path, w, h, edges.fitGuides(w, h), padding, color.titleInk(), opacity,
                    guide, link.titleInk(), { update("text_box", it.json()) }, regions = regions,
                    changeRegions = ::setRegions) { updateCuts(it, w, h) }
                if (edges[1] + edges[3] >= w || edges[0] + edges[2] >= h) Small("九宫格中心至少要保留一个像素。")
            }
        }
        TextButton(onClick = { manual = !manual }) { Text(if (manual) "收起手动配置" else "手动配置") }
        if (manual && needsImage) {
            Small("静态基图")
            AdminField("存储对象路径", base) { base = it }
            Choices("静态格式", format, listOf("webp", "avif", "png", "jpeg").associateWith { it }) { format = it }
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Box(Modifier.weight(1f)) { AdminField("宽度", width) { width = it } }
                Box(Modifier.weight(1f)) { AdminField("高度", height) { height = it } }
            }
            AdminField("动态对象路径（可选）", animation) { animation = it }
            if (animation.isNotBlank()) Choices("动效格式", motion, listOf("rive", "dotlottie", "animated_webp",
                "animated_avif", "hevc_alpha", "webm_alpha").associateWith { it }) { motion = it }
            AdminField("渲染参数 · JSON", render, 8) { render = it }
        }
        if (manual) AdminField("样式 · JSON", style, 8) { style = it }
        TextButton(onClick = { preview = !preview }) { Text(if (preview) "收起" else "预览元数据") }
        if (preview) Text(payload()?.toString(2) ?: "请检查数字和 JSON 格式。")
        Button(onClick = {
            val body = payload()
            if (body == null) Calls.notice("请检查尺寸、排序和 JSON 格式。")
            else {
                val save = { hub.submit(obj("kind" to "cosmetic", "body" to body, "id" to original.number("id"))) }
                if (!active && original.optBoolean("active")) hub.ask("下架并让所有成员卸下此装扮？", save)
                else save()
            }
        }, enabled = !hub.busy && !MediaFiles.importingArt && (!needsImage || base.isNotBlank()) && name.isNotBlank()
            && (kind != "title" || pictureOnly || (title.isNotBlank() && (color.isBlank() || emblem.color != null)
                && (background.isBlank() || emblem.background != null)))) { Text("保存装扮") }
    }
}
