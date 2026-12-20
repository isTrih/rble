package com.chaozj.rble

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.TextObfuscationMode
import androidx.compose.foundation.text.input.clearText
import androidx.compose.ui.platform.LocalContext
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.autofill.ContentType
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.contentType
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun Login(state: CallState) {
    var host by rememberSaveable(state.host) { mutableStateOf(state.host) }
    var showHost by rememberSaveable { mutableStateOf(false) }
    var username by rememberSaveable { mutableStateOf("") }
    // Never place either credential into saved instance state.
    val password = remember { TextFieldState() }
    val invite = remember { TextFieldState() }
    var rememberLogin by rememberSaveable { mutableStateOf(true) }
    var register by rememberSaveable { mutableStateOf(false) }
    var reset by rememberSaveable { mutableStateOf(false) }
    var lastReset by rememberSaveable { mutableIntStateOf(state.resetRevision) }
    LaunchedEffect(state.resetRevision) {
        if (state.resetRevision != lastReset) {
            lastReset = state.resetRevision
            if (reset) {
                password.clearText()
                invite.clearText()
                reset = false
            }
        }
    }
    var checks by remember(state.ready, state.busy, state.inCall) { mutableStateOf(false) }
    var about by remember { mutableStateOf(false) }
    val scroll = rememberScrollState()
    if (checks) {
        DeviceCheckScreen(host.trim().ifEmpty { "chat.trih.top" }) { checks = false }
        return
    }
    val enabled = state.ready && !state.busy && !state.inCall
    val submit = enabled && !AppUpdates.required && (reset || username.isNotBlank()) && password.text.isNotEmpty() &&
        ((!register && !reset) || invite.text.isNotBlank())
    val focus = LocalFocusManager.current
    val context = LocalContext.current
    val lan = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
        Calls.notice(if (allowed) "已允许访问局域网" else "未授权局域网，公网服务器仍可连接。")
    }
    fun login() {
        if (!submit) return
        focus.clearFocus()
        val accepted = if (reset) Native.command("reset", "host" to host.trim(), "password" to password.text.toString(), "code" to invite.text.toString().trim())
        else Native.command("login", "host" to host.trim(), "username" to username.trim(),
            "password" to password.text.toString(), "invite" to invite.text.toString().trim().takeIf { register }, "remember" to rememberLogin)
        if (accepted) {
            password.clearText()
            if (reset) invite.clearText()
        }
    }
    Column(
        Modifier.widthIn(max = 440.dp).fillMaxWidth().verticalScroll(scroll)
            .padding(horizontal = 28.dp, vertical = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
            Brand(84)
            IconButton(onClick = { focus.clearFocus(); checks = true }, enabled = enabled,
                modifier = Modifier.align(Alignment.TopStart)) {
                Glyph(R.drawable.ic_headphones, "连接与声音", 24, colors.primary)
            }
            IconButton(onClick = { focus.clearFocus(); about = true }, modifier = Modifier.align(Alignment.TopEnd)) {
                Glyph(R.drawable.ic_info, "关于 Rble", 24, colors.primary)
            }
        }
        Text("Rble", fontSize = 34.sp, fontWeight = FontWeight.ExtraBold, letterSpacing = (-1).sp)
        if (showHost) {
            OutlinedTextField(host, { host = it }, Modifier.fillMaxWidth(), label = { Text("服务器域名或 IP") },
                singleLine = true, enabled = enabled, shape = RoundedCornerShape(16.dp),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next),
                trailingIcon = { IconButton(onClick = { host = host.trim().ifEmpty { "chat.trih.top" }; showHost = false }) {
                    Glyph(R.drawable.ic_check, "确定服务器")
                } })
            if (Build.VERSION.SDK_INT >= 37 &&
                context.checkSelfPermission(Manifest.permission.ACCESS_LOCAL_NETWORK) != PackageManager.PERMISSION_GRANTED) {
                TextButton(onClick = { lan.launch(Manifest.permission.ACCESS_LOCAL_NETWORK) }) {
                    Text("允许连接局域网服务器")
                }
            }
        } else {
            TextButton(onClick = { showHost = true }, enabled = enabled) {
                Glyph(R.drawable.ic_globe, size = 16)
                Spacer(Modifier.width(6.dp))
                Text(host, maxLines = 1)
                Glyph(R.drawable.ic_chevron_right, "更换服务器", 16)
            }
        }
        val shape = RoundedCornerShape(16.dp)
        if (!reset) {
            OutlinedTextField(username, { username = it }, Modifier.fillMaxWidth().semantics { contentType = ContentType.Username },
                label = { Text("用户名") }, leadingIcon = { Glyph(R.drawable.ic_user_round) },
                enabled = enabled, shape = shape, singleLine = true,
                keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Next))
        }
        if (register || reset) {
            OutlinedSecureTextField(invite, Modifier.fillMaxWidth(),
                label = { Text(if (register) "邀请码" else "重置码") }, leadingIcon = { Glyph(R.drawable.ic_shield_check) },
                textObfuscationMode = TextObfuscationMode.Hidden, enabled = enabled, shape = shape,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Next))
        }
        OutlinedSecureTextField(password, Modifier.fillMaxWidth().semantics {
            contentType = if (reset || register) ContentType.NewPassword else ContentType.Password
        }, label = { Text(if (reset || register) "新密码 · 8–128 个字符" else "密码") },
            enabled = enabled, shape = shape, leadingIcon = { Glyph(R.drawable.ic_lock_keyhole) },
            textObfuscationMode = TextObfuscationMode.Hidden,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
            onKeyboardAction = { login() })
        if (reset) {
            Small("请私下向服务器管理员领取重置码，15 分钟内有效。", maxLines = 3)
        } else {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Checkbox(rememberLogin, { rememberLogin = it }, enabled = enabled)
                Text("保持登录", fontSize = 14.sp)
                Spacer(Modifier.weight(1f))
                if (!register) TextButton(onClick = { reset = true; password.clearText(); invite.clearText() }, enabled = enabled) { Text("重置密码") }
            }
        }
        Button(onClick = { login() }, modifier = Modifier.fillMaxWidth().height(54.dp), enabled = submit, shape = shape) {
            if (state.busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
            else Text(when { reset -> "确认重置"; register -> "注册并登录"; else -> "登录" }, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
        }
        if (state.resume && !AppUpdates.required && !register && !reset && !state.busy && host == state.host)
            TextButton(onClick = { Native.command("resume", "host" to host) }) { Text("恢复上次登录") }
        TextButton(onClick = { register = !register && !reset; reset = false; invite.clearText(); password.clearText() }, enabled = enabled) {
            Text(if (register || reset) "返回登录" else "使用邀请码注册")
        }
        if (AppUpdates.required || (!register && !reset)) UpdateButton(editing = username.isNotEmpty() || password.text.isNotEmpty() || invite.text.isNotEmpty() || showHost)
    }
    if (about) About(close = { about = false }, showUpdate = false)
}
