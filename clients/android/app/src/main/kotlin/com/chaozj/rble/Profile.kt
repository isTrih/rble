package com.chaozj.rble

import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.saveable.rememberSaveable
import java.io.File
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import java.text.DateFormat
import java.util.Date

@Composable
private fun ActionRow(icon: Int, label: String, action: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = action).padding(17.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        Glyph(icon, color = colors.primary)
        Text(label, Modifier.weight(1f))
        Glyph(R.drawable.ic_chevron_right, size = 17, color = colors.onSurfaceVariant)
    }
}

@Composable
internal fun Option(label: String, checked: Boolean, toggle: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().clickable { toggle(!checked) }.padding(horizontal = 18.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f))
        Switch(checked, toggle)
    }
}

internal fun date(seconds: Long) = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(seconds * 1000))

@Composable
internal fun About(close: () -> Unit, showUpdate: Boolean = true) {
    val uri = LocalUriHandler.current
    val context = LocalContext.current
    var credits by remember { mutableStateOf<List<String>?>(null) }
    AlertDialog(onDismissRequest = close, title = { Text("关于 Rble") }, text = {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Brand(58)
            Text("Rble ${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE}) · arm64")
            if (credits == null && showUpdate) UpdateButton()
            TextButton(onClick = { runCatching { uri.openUri("https://github.com/isTrih/rble") } }) { Text("三氢 @istrih ↗") }
            TextButton(onClick = {
                runCatching { uri.openUri("https://istrih.github.io/rble-docs/documentation/using/privacy/") }
                    .onFailure { Calls.notice("无法打开隐私说明") }
            }) { Text("隐私与数据使用 ↗") }
            Small("IP 归属地数据由纯真 CZ88 提供")
            Small("Toss Face · Toss Team")
            if (credits == null) {
                val scope = rememberCoroutineScope()
                TextButton(onClick = {
                    scope.launch {
                        credits = withContext(Dispatchers.IO) {
                            context.assets.open("Third-Party.txt").bufferedReader().use { it.readText().chunked(1600) }
                        }
                    }
                }) { Text("开源许可") }
            } else {
                LazyColumn(Modifier.heightIn(max = 250.dp)) {
                    items(credits.orEmpty()) { Text(it, fontSize = 12.sp, lineHeight = 17.sp) }
                }
            }
        }
    }, confirmButton = { TextButton(onClick = close) { Text("关闭") } })
}

@Composable
private fun DiagnosticsPane(state: CallState) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var pending by rememberSaveable { mutableStateOf(false) }
    var request by rememberSaveable { mutableIntStateOf(0) }
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
        val file = File(context.noBackupFilesDir, "diagnostics/Rble-debug.jsonl")
        if (uri != null) scope.launch {
            val ok = withContext(Dispatchers.IO) {
                runCatching {
                    require(file.isFile && file.length() <= 1024 * 1024)
                    file.inputStream().use { input ->
                        checkNotNull(context.contentResolver.openOutputStream(uri, "wt")).use { input.copyTo(it) }
                    }
                }.isSuccess
            }
            Calls.notice(if (ok) "诊断记录已保存。" else "无法保存诊断记录。")
        }
    }
    LaunchedEffect(Unit) { Native.command("debug", "action" to "status") }
    LaunchedEffect(state.debugExport) {
        if (pending && request != state.debugExport) {
            pending = false
            save.launch("Rble-debug.jsonl")
        }
    }
    Pane {
        Option("本机诊断", state.debugEnabled) {
            Native.command("debug", "action" to if (it) "enable" else "disable")
        }
        Small("本机最多保留 1 MiB 记录，不含聊天内容、语音、地址或凭据。", Modifier.padding(horizontal = 16.dp))
        Row(Modifier.padding(horizontal = 6.dp)) {
            TextButton(onClick = {
                request = state.debugExport
                pending = Native.command("debug", "action" to "export")
            }) { Text("导出记录") }
            TextButton(onClick = { pending = false; Native.command("debug", "action" to "clear") }) { Text("清空") }
        }
    }
}

@Composable
internal fun Profile(state: CallState, account: Account, picture: CallPicture) {
    var sheet by remember { mutableStateOf("") }
    val close = { sheet = ""; Calls.history(null) }
    val audio = state.audio
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        item {
            Pane {
                Row(Modifier.fillMaxWidth().clickable { sheet = "编辑资料" }.padding(18.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Monogram(account.nickname, size = 54, asset = account.avatar, worn = account.worn)
                    Column(Modifier.weight(1f)) {
                        Text(account.nickname, fontWeight = FontWeight.SemiBold, fontSize = 19.sp)
                        Small("@${account.name} · Lv.${account.level}")
                        if (account.bio.isNotEmpty()) Small(account.bio)
                    }
                    Glyph(R.drawable.ic_square_pen, "编辑资料", color = colors.primary)
                }
            }
        }
        if (state.canAvatar) item {
            Pane {
                ProfileBanner(account.cover)
                Row(Modifier.fillMaxWidth().padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                    MediaPicker(avatar = true, use = PictureUse.Cover)
                    if (account.cover != null) TextButton(onClick = { MediaFiles.clearPicture(PictureUse.Cover) },
                        enabled = !MediaFiles.busy) { Text("恢复默认封面") }
                }
                Row(Modifier.fillMaxWidth().padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                    MediaPicker(avatar = true)
                    if (account.avatar != null) TextButton(onClick = MediaFiles::clearAvatar, enabled = !MediaFiles.busy) { Text("恢复默认头像") }
                    if (MediaFiles.avatar) TextButton(onClick = MediaFiles::cancel) { Text("取消") }
                }
            }
        }
        item {
            Pane {
                (LocalActivity.current as? MainActivity)?.let { activity ->
                    val label = if (android.os.Build.VERSION.SDK_INT >= 33) "隐藏多任务预览" else "隐藏多任务预览并禁止截屏"
                    Option(label, activity.hideInSwitcher, activity::setPreviewHidden)
                }
                ServerIconOption()
                if (picture.supported) Option("通话时自动画中画", picture.enabled, picture::enable)
                val tune = audio.tuning
                Text("发送音质 · kbps", Modifier.padding(horizontal = 16.dp, vertical = 6.dp))
                Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    for ((value, label) in listOf("economy" to "省流 32", "balanced" to "均衡 48", "high" to "高清 64")) {
                        FilterChip(selected = tune.quality == value,
                            onClick = { Calls.tune(tune.copy(quality = value)) }, label = { Text(label) })
                    }
                }
                Option("麦克风低频过滤", tune.lowCut) { Calls.tune(tune.copy(lowCut = it)) }
                Option("收听时过滤低频和嗡声", tune.listenLowCut) { Calls.tune(tune.copy(listenLowCut = it)) }
                Option("按住说话", audio.ptt) { Calls.audio(audio.copy(ptt = it)) }
                Option("背景降噪（含电流声）", audio.denoise) { Calls.audio(audio.copy(denoise = it)) }
                Option("回声消除", audio.echo) { Calls.audio(audio.copy(echo = it)) }
                Option("同频道入场提示音", audio.joinSound) { Calls.audio(audio.copy(joinSound = it)) }
                if (state.inCall) {
                    OutputMenu(state)
                    ActionRow(R.drawable.ic_audio_lines, "通话质量") { Native.command("diagnostics") }
                    if (state.diagnostics.isNotBlank()) Small(state.diagnostics, Modifier.padding(16.dp))
                }
            }
        }
        item {
            Pane {
                if (account.manages) ActionRow(R.drawable.ic_settings_2, "管理中心") { sheet = "管理中心" }
                ActionRow(R.drawable.ic_palette, "我的装扮") { Native.command("inventory"); sheet = "我的装扮" }
                ActionRow(R.drawable.ic_smartphone, "登录设备") { Native.command("devices"); sheet = "登录设备" }
                ActionRow(R.drawable.ic_shield_check, "我的连接记录") { sheet = "我的连接记录" }
                val context = LocalContext.current
                LaunchedEffect(Unit) { MediaFiles.mediaCache() }
                val usage = MediaFiles.cacheBytes?.let { android.text.format.Formatter.formatFileSize(context, it) }
                ActionRow(R.drawable.ic_folder, "媒体缓存  " + if (MediaFiles.checkingCache) "处理中…" else usage.orEmpty()) {
                    if (!MediaFiles.checkingCache) sheet = "媒体缓存"
                }
                ActionRow(R.drawable.ic_info, if (AppUpdates.label == null) "关于 Rble" else "关于 Rble · 更新已就绪") { sheet = "关于 Rble" }
            }
        }
        item { DiagnosticsPane(state) }
        item {
            TextButton(onClick = { sheet = "退出登录" }, modifier = Modifier.fillMaxWidth()) {
                Text("退出登录", color = colors.error)
            }
        }
    }
    when (sheet) {
        "管理中心" -> if (account.manages) Management(state, account, close)
        "媒体缓存" -> AlertDialog(onDismissRequest = close, title = { Text("清理媒体缓存？") },
            text = { Text("只清理此账号在本机的头像、图片和视频缓存。消息和已保存的文件会保留。") },
            confirmButton = { TextButton(onClick = { MediaFiles.mediaCache(true); close() }) { Text("清理缓存") } },
            dismissButton = { TextButton(onClick = close) { Text("取消") } })
        "关于 Rble" -> About(close)
        "编辑资料" -> {
            var nickname by remember { mutableStateOf(account.nickname) }
            var bio by remember { mutableStateOf(account.bio) }
            var pending by rememberSaveable { mutableStateOf<Int?>(null) }
            LaunchedEffect(state.profileResult) {
                val result = state.profileResult ?: return@LaunchedEffect
                if (result.first == pending) {
                    pending = null
                    if (result.second) close()
                }
            }
            AlertDialog(onDismissRequest = close, title = { Text(sheet) }, text = {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedTextField(nickname, { nickname = it }, visualTransformation = emojiInput(), enabled = pending == null, label = { Text("昵称") }, singleLine = true)
                    OutlinedTextField(bio, { bio = it }, visualTransformation = emojiInput(), enabled = pending == null, label = { Text("简介") }, maxLines = 5)
                    SelectionContainer { Small("ID  ${account.id}") }
                }
            }, confirmButton = { TextButton(enabled = nickname.isNotBlank() && pending == null, onClick = {
                val id = kotlin.random.Random.nextInt(1, Int.MAX_VALUE)
                if (Native.command("profile", "request" to id, "nickname" to nickname.trim(), "bio" to bio.trim())) pending = id
            }) { Text(if (pending == null) "保存" else "保存中…") } }, dismissButton = { TextButton(onClick = close) { Text("取消") } })
        }
        "退出登录" -> AlertDialog(onDismissRequest = close, title = { Text("退出当前账号？") },
            text = { Text("本机保存的登录状态会一并移除。") },
            confirmButton = { TextButton(onClick = { Calls.leave(); Native.command("logout"); close() }) { Text("退出登录") } },
            dismissButton = { TextButton(onClick = close) { Text("取消") } })
        "我的连接记录" -> AlertDialog(onDismissRequest = close, properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
            title = { Text(sheet) }, text = { Box(Modifier.heightIn(max = 420.dp)) { HistoryRecords(state, account.id) } },
            confirmButton = { TextButton(onClick = close) { Text("关闭") } })
        "登录设备", "我的装扮" -> {
            AlertDialog(onDismissRequest = close,
                title = { Text(sheet) }, text = {
                LazyColumn(Modifier.heightIn(max = 420.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    when (sheet) {
                        "登录设备" -> items(state.devices, key = { it.id }) { device ->
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Column(Modifier.weight(1f)) {
                                    Text(device.name)
                                    Small("到期 " + date(device.expires))
                                }
                                if (device.current) Small("此设备") else TextButton(onClick = {
                                    Native.command("revoke", "id" to device.id)
                                }) { Text("下线") }
                            }
                        }
                        else -> {
                            if (state.grants.isEmpty()) item { Small("暂无装扮") }
                            items(state.grants, key = { it.id }) { grant ->
                                val wearing = grant.id in state.worn
                                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                    if (grant.title != null) {
                                        TitlePlate(grant.title, 88.dp)
                                        Spacer(Modifier.width(6.dp))
                                    } else decoration(grant.art)?.let { skin ->
                                        Box(Modifier.size(if (grant.kind == "badge") 64.dp else 36.dp, 36.dp)) {
                                            Art(skin.base, Modifier.matchParentSize(), contain = true)
                                            skin.layers.forEach { Art(it, Modifier.matchParentSize(), contain = true) }
                                        }
                                        Spacer(Modifier.width(8.dp))
                                    }
                                    Text(grant.name, Modifier.weight(1f))
                                    if (wearing && grant.ordered) {
                                        val peers = state.worn.filter { id -> state.grants.any { it.id == id && it.kind == grant.kind } }
                                        val index = peers.indexOf(grant.id)
                                        for (change in listOf(-1, 1)) {
                                            val target = peers.getOrNull(index + change) ?: continue
                                            TextButton(onClick = {
                                                val updated = state.worn.map { id -> when (id) {
                                                    target -> grant.id
                                                    grant.id -> target
                                                    else -> id
                                                } }
                                                Native.command("wear", "grant_ids" to JSONArray(updated))
                                            }, modifier = Modifier.widthIn(min = 44.dp), contentPadding = PaddingValues(3.dp)) {
                                                Text(if (change == -1) "上移" else "下移")
                                            }
                                        }
                                    }
                                    TextButton(onClick = {
                                        val updated = grant.toggle(state.grants, state.worn)
                                        if (updated == null) Calls.notice("头衔和徽章各可佩戴 16 件。")
                                        else Native.command("wear", "grant_ids" to JSONArray(updated))
                                    }) { Text(if (wearing) "取下" else "佩戴") }
                                }
                            }
                        }
                    }
                }
            }, confirmButton = { TextButton(onClick = close) { Text("关闭") } })
        }
    }
}
