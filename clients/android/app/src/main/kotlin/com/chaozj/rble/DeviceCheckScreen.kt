package com.chaozj.rble

import android.Manifest
import android.content.Intent
import android.media.AudioManager
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import com.chaozj.rble.DeviceCheck.Mode

@Composable
internal fun DeviceCheckScreen(host: String, dismiss: () -> Unit) {
    val check = DeviceCheck
    var denoise by remember { mutableStateOf(true) }
    var help by remember { mutableStateOf(false) }
    val network = check.mode == Mode.Network
    val listening = check.mode == Mode.Audio || check.mode == Mode.Permission
    // The system permission dialog temporarily pauses the activity. Backgrounding
    // it invalidates the request. No saved state may restart a microphone.
    LifecycleEventEffect(Lifecycle.Event.ON_PAUSE) {
        if (check.mode != Mode.Permission) check.stop()
    }
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { check.stop() }
    DisposableEffect(Unit) { onDispose { check.clear() } }
    if (check.mode == Mode.Permission) key(check.request) { MicrophonePermission(check.request, denoise) }
    fun close() { check.clear(); dismiss() }
    BackHandler(onBack = ::close)
    Column(Modifier.widthIn(max = 560.dp).fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(6.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = ::close) { Glyph(R.drawable.ic_arrow_left, "关闭检测") }
            Text("连接与声音", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            IconButton(onClick = { help = true }, enabled = !listening) { Glyph(R.drawable.ic_info, "检测说明") }
        }
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Pane {
                Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Glyph(R.drawable.ic_globe, color = colors.primary)
                        Text(host, Modifier.padding(start = 10.dp).weight(1f), maxLines = 1,
                            overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.Bold)
                        if (network) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                    }
                    HorizontalDivider()
                    val result = check.report
                    Reading("账号服务", result?.accounts)
                    Reading("语音握手", result?.voice)
                    Reading("UDP 往返", result?.udp, skipped = result != null && result.udp == null)
                    FilledTonalButton(onClick = { if (network) check.stop() else check.network(host) },
                        enabled = !listening, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                        Text(if (network) "取消检测" else if (result == null) "检测连接" else "重新检测")
                    }
                }
            }
            Pane {
                Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("本地试音", Modifier.weight(1f), fontWeight = FontWeight.Bold)
                        Text("降噪", style = MaterialTheme.typography.bodyMedium)
                        Switch(denoise, { denoise = it }, Modifier.padding(start = 8.dp)
                            .semantics { contentDescription = "试音降噪" }, enabled = !listening)
                    }
                    SoundMeter(check.sample, check.status)
                    Small("录音只在本机回放，结束后自动清除。")
                    if (check.denied) {
                        val context = LocalContext.current
                        TextButton(onClick = {
                            context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                Uri.fromParts("package", context.packageName, null)))
                        }) { Text("前往应用设置") }
                    }
                }
            }
            Spacer(Modifier.height(4.dp))
        }
        Button(onClick = { if (listening) check.stop() else check.record() },
            modifier = Modifier.padding(16.dp).fillMaxWidth().heightIn(min = 54.dp),
            colors = ButtonDefaults.buttonColors(containerColor = if (listening) colors.error else colors.primary),
            enabled = !network) {
            Glyph(if (listening) R.drawable.ic_x else R.drawable.ic_audio_lines)
            Spacer(Modifier.width(8.dp))
            Text(if (listening) "停止" else "录 3 秒并回放", style = MaterialTheme.typography.titleMedium)
        }
    }
    if (help) AlertDialog(onDismissRequest = { help = false }, title = { Text("检测说明") },
        text = { Text("连接检测会检查账号服务和语音握手，再测一次 UDP 往返。UDP 未响应时仍可尝试 TLS 语音。检测无需登录，也不会加入频道。") },
        confirmButton = { TextButton(onClick = { help = false }) { Text("知道了") } })
}

@Composable
private fun MicrophonePermission(id: Int, denoise: Boolean) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val state by lifecycle.currentStateAsState()
    val manager = LocalContext.current.applicationContext.getSystemService(AudioManager::class.java)
    var result by remember { mutableStateOf<Boolean?>(null) }
    val mic = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { result = it }
    LaunchedEffect(Unit) {
        if (Calls.hasMic()) result = true else mic.launch(Manifest.permission.RECORD_AUDIO)
    }
    LaunchedEffect(state, result) {
        if (state == Lifecycle.State.RESUMED && lifecycle.currentState == Lifecycle.State.RESUMED)
            result?.let { DeviceCheck.permission(id, it, manager, denoise) }
    }
}

@Composable
private fun Reading(label: String, reading: CheckReading?, skipped: Boolean = false) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(label, Modifier.weight(1f))
        Text(reading?.text ?: if (skipped) "已跳过" else "—", color = when (reading?.ok) {
            true -> colors.tertiary
            false -> colors.error
            null -> colors.onSurfaceVariant
        })
    }
}

@Composable
private fun SoundMeter(sample: CheckSample?, status: String) {
    val playing = sample?.phase == "playing"
    val active = if (playing) colors.tertiary else colors.primary
    val inactive = colors.surfaceVariant
    Row(verticalAlignment = Alignment.CenterVertically) {
        Glyph(if (playing) R.drawable.ic_volume_2 else R.drawable.ic_mic, color = active)
        Text(status.ifEmpty { "试着说一句话" }, Modifier.padding(start = 10.dp))
    }
    Canvas(Modifier.fillMaxWidth().height(26.dp)) {
        val step = size.width / 28
        repeat(28) { i ->
            drawRoundRect(if (i * 100 < (sample?.level ?: 0) * 28) active else inactive,
                Offset(i * step, 0f), Size(step * 0.72f, size.height), CornerRadius(step / 4))
        }
    }
    LinearProgressIndicator(progress = { (sample?.progress ?: 0) / 100f }, color = active,
        modifier = Modifier.fillMaxWidth().semantics { contentDescription = if (playing) "回放进度" else "录音进度" })
}
