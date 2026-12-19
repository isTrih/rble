package com.chaozj.rble

import android.graphics.BitmapFactory
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts.PickVisualMedia
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
internal fun MediaPicker(avatar: Boolean, enabled: Boolean = true) {
    val resolver = LocalContext.current.contentResolver
    var editor by remember { mutableStateOf<ChatEditor?>(null) }
    var user by remember { mutableStateOf<Long?>(null) }
    val launcher = rememberLauncherForActivityResult(PickVisualMedia()) { uri ->
        if (uri != null && uri.scheme == "content" && Calls.current.account?.id == user &&
            (avatar || editor === MediaFiles.editor)) {
            val movie = runCatching { resolver.getType(uri)?.startsWith("video/") == true }.getOrDefault(false)
            MediaFiles.select(avatar, movie) { resolver.openInputStream(uri) }
        }
        editor = null
        user = null
    }
    val pick: () -> Unit = {
        editor = MediaFiles.editor
        user = Calls.current.account?.id
        launcher.launch(PickVisualMediaRequest(if (avatar) PickVisualMedia.ImageOnly else PickVisualMedia.ImageAndVideo))
    }
    if (avatar) TextButton(onClick = pick, enabled = enabled && !MediaFiles.busy) {
        Text(if (MediaFiles.avatar) "处理中…" else "更换头像")
    } else IconButton(onClick = pick, enabled = enabled && !MediaFiles.busy) { Glyph(R.drawable.ic_image, "照片或视频") }
}

@Composable
internal fun LocalPicture(key: PictureKey, modifier: Modifier, fill: Boolean = false) {
    val lifecycle by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    if (!LocalMediaReady.current || !lifecycle.isAtLeast(Lifecycle.State.STARTED)) return
    val bitmap by produceState<android.graphics.Bitmap?>(null, key) {
        value = null
        val path = MediaFiles.preview(key)
        if (path != null) value = withContext(Dispatchers.IO) { BitmapFactory.decodeFile(path) }
    }
    bitmap?.let { Image(it.asImageBitmap(), null, modifier, contentScale = if (fill) ContentScale.Crop else ContentScale.Fit) }
}

@Composable
internal fun AttachmentTile(file: Attachment) {
    val key = file.picture
    if (key == null) {
        TextButton(onClick = { MediaFiles.open(file) }) {
            Glyph(R.drawable.ic_link_2, size = 17)
            Text(if (file.video) " 外部视频" else " 外部图片")
        }
    } else {
        Box(Modifier.fillMaxWidth().height(154.dp).clip(RoundedCornerShape(12.dp))
            .background(colors.surfaceContainerLow).clickable(onClickLabel = if (file.video) "打开视频" else "打开图片") {
                MediaFiles.open(file)
            }, contentAlignment = Alignment.Center) {
            Glyph(if (file.video) R.drawable.ic_film else R.drawable.ic_image, size = 26, color = colors.primary)
            LocalPicture(key, Modifier.fillMaxSize())
            if (file.video) Surface(shape = RoundedCornerShape(22.dp), color = colors.surface.copy(alpha = 0.84f)) {
                Box(Modifier.size(44.dp), contentAlignment = Alignment.Center) { Glyph(R.drawable.ic_play, "播放") }
            }
        }
    }
}

@Composable
internal fun MediaDialog() {
    val link = MediaFiles.link ?: return
    val uri = LocalUriHandler.current
    val cancel = { MediaFiles.link = null }
    AlertDialog(onDismissRequest = cancel, title = { Text("在浏览器中打开？") }, text = { Small(link, maxLines = 5) },
        dismissButton = { TextButton(onClick = cancel) { Text("取消") } },
        confirmButton = { TextButton(onClick = {
            cancel()
            if (safeLink(link)) runCatching { uri.openUri(link) }.onFailure { Calls.notice("无法打开链接") }
        }) { Text("打开") } })
}

@Composable
internal fun PendingFiles(editor: ChatEditor, enabled: Boolean) {
    if (editor.parts.isEmpty() && (!MediaFiles.busy || MediaFiles.avatar)) return
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
        for (part in editor.parts) {
            Box(Modifier.size(48.dp).clip(RoundedCornerShape(8.dp)).background(colors.primaryContainer)
                .clickable(enabled, onClickLabel = "移除附件") { editor.remove(part) }, contentAlignment = Alignment.Center) {
                Glyph(if (part.video) R.drawable.ic_film else R.drawable.ic_image, size = 18, color = colors.onPrimaryContainer)
                part.picture?.let { LocalPicture(it, Modifier.fillMaxSize(), fill = true) }
                Surface(Modifier.align(Alignment.TopEnd), shape = RoundedCornerShape(10.dp)) {
                    Glyph(R.drawable.ic_x, "移除附件", 16)
                }
            }
        }
        if (MediaFiles.busy && !MediaFiles.avatar) {
            CircularProgressIndicator(Modifier.size(19.dp), strokeWidth = 2.dp)
            IconButton(onClick = MediaFiles::cancel) { Glyph(R.drawable.ic_x, "取消上传") }
        }
    }
}

@Composable
internal fun AddContent(page: Chat, enabled: Boolean, card: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    var video by remember { mutableStateOf<Boolean?>(null) }
    Box {
        IconButton(onClick = { if (page.upload) menu = true else card() }, enabled = enabled) {
            Glyph(R.drawable.ic_plus, "添加内容")
        }
        DropdownMenu(menu, onDismissRequest = { menu = false }) {
            DropdownMenuItem(text = { Text("添加卡片") }, onClick = { menu = false; card() })
            for (movie in listOf(false, true)) DropdownMenuItem(
                text = { Text(if (movie) "视频链接" else "图片链接") },
                enabled = !MediaFiles.busy && MediaFiles.editor.parts.size < 4,
                onClick = { menu = false; video = movie })
        }
    }
    video?.let { movie ->
        var link by remember { mutableStateOf("") }
        AlertDialog(onDismissRequest = { video = null }, title = { Text(if (movie) "视频链接" else "图片链接") },
            text = { OutlinedTextField(link, { if (it.length <= 1024) link = it }, placeholder = { Text("https://…") }, singleLine = true) },
            dismissButton = { TextButton(onClick = { video = null }) { Text("取消") } },
            confirmButton = { TextButton(enabled = enabled && safeLink(link.trim()), onClick = {
                MediaFiles.editor.add(Attachment(if (movie) "external_video" else "external_image", null, link.trim()))
                video = null
            }) { Text("添加") } })
    }
}
