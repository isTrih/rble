package com.chaozj.rble

import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date

@Composable
internal fun FilesButton(key: String? = null) {
    val label = if (key == null) "服务器文件" else "频道文件"
    IconButton(onClick = { ChannelFiles.show(key) }, modifier = Modifier.testTag(if (key == null) "server-files" else "channel-files")) {
        Glyph(if (ChannelFiles.busy) R.drawable.ic_folder_open else R.drawable.ic_folder, label, color = colors.primary)
    }
}

@Composable
internal fun FileBrowser() {
    val library = ChannelFiles
    val page = library.page
    val context = LocalContext.current
    val folder = page?.current
    val previous = { if (library.folder != null) library.show(null) else library.shown = false }
    var importInto by remember { mutableStateOf<String?>(null) }
    var confirm by remember { mutableStateOf<SharedFile?>(null) }
    var exportId by rememberSaveable { mutableIntStateOf(0) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        importInto?.let { key -> if (uri != null) library.upload(uri, key) }
        importInto = null
    }
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
        library.save(uri, exportId)
        exportId = 0
    }
    LaunchedEffect(library.saveRequest) {
        library.saveRequest?.let { id ->
            if (exportId != id) {
                exportId = id
                save.launch(library.label)
            }
        }
    }
    BackHandler { previous() }
    val item = confirm
    if (item != null) AlertDialog(onDismissRequest = { confirm = null }, title = { Text("从频道移除这个文件？") },
        text = { Text(item.name) }, confirmButton = {
            TextButton(onClick = { confirm = null; library.select(item, remove = true) }) { Text("移除", color = colors.error) }
        }, dismissButton = { TextButton(onClick = { confirm = null }) { Text("取消") } })
    Column(Modifier.fillMaxSize().padding(horizontal = 12.dp).testTag("file-browser")) {
        Row(Modifier.fillMaxWidth().height(58.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = previous) { Glyph(R.drawable.ic_arrow_left, if (library.folder != null) "所有频道" else "返回") }
            Text(folder?.name ?: "服务器文件", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            IconButton(onClick = library::refresh, enabled = !library.loading) { Glyph(R.drawable.ic_refresh_cw, "刷新") }
            if (folder?.upload == true) {
                FilledTonalIconButton(onClick = {
                    importInto = folder.key
                    picker.launch(arrayOf("*/*"))
                }, enabled = !library.busy) { Glyph(R.drawable.ic_upload, "上传文件") }
            }
            if (library.folder != null) IconButton(onClick = { library.shown = false }) { Glyph(R.drawable.ic_x, "关闭文件") }
        }
        if (library.busy) {
            Surface(shape = RoundedCornerShape(16.dp), color = colors.surfaceContainer) {
                Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(library.label, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                    LinearProgressIndicator(progress = { library.progress }, modifier = Modifier.fillMaxWidth())
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Small(library.status, Modifier.weight(1f))
                        if (library.canCancel) TextButton(onClick = library::cancel) { Text("取消") }
                    }
                }
            }
            Spacer(Modifier.height(8.dp))
        }
        if (library.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
        else if (page == null) TextButton(onClick = library::refresh) { Text("重新加载") }
        else LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (folder == null) {
                if (page.folders.isEmpty()) item { Small("暂无可见目录") }
                items(page.folders, key = { it.key }) { dir ->
                    Surface(shape = RoundedCornerShape(14.dp)) {
                        Row(Modifier.fillMaxWidth().clickable { library.show(dir.key) }.padding(16.dp),
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            Glyph(R.drawable.ic_folder, color = colors.primary)
                            Text(dir.name, Modifier.weight(1f), maxLines = 2, overflow = TextOverflow.Ellipsis)
                            Small("${dir.count} 个文件")
                            Glyph(R.drawable.ic_chevron_right, size = 18)
                        }
                    }
                }
            } else {
                if (page.files.isEmpty()) item { Small("这个频道还没有文件") }
                items(page.files, key = { it.id }) { file ->
                    Surface(shape = RoundedCornerShape(14.dp)) {
                        Row(Modifier.fillMaxWidth().padding(start = 14.dp, top = 12.dp, end = 6.dp, bottom = 12.dp),
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            Glyph(R.drawable.ic_file, size = 24, color = colors.primary)
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                Text(file.name, maxLines = 2, fontWeight = FontWeight.Medium, overflow = TextOverflow.Ellipsis)
                                Small(file.uploader + " · " + Formatter.formatShortFileSize(context, file.bytes))
                                Small(remember(file.created) { DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(file.created * 1000)) })
                            }
                            IconButton(onClick = { library.select(file) }, enabled = !library.busy) { Glyph(R.drawable.ic_download, "下载", color = colors.primary) }
                            if (file.remove) IconButton(onClick = { confirm = file }, enabled = !library.busy) {
                                Glyph(R.drawable.ic_trash_2, "移除文件", color = colors.error)
                            }
                        }
                    }
                }
                if (library.history.isNotEmpty() || page.before != null) item {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                        TextButton(onClick = library::previous, enabled = library.history.isNotEmpty()) { Text("上一页") }
                        TextButton(onClick = library::more, enabled = page.before != null) { Text("下一页") }
                    }
                }
            }
        }
    }
}
