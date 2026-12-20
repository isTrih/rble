package com.chaozj.rble

import android.app.Application
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import androidx.activity.compose.LocalActivity
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.core.content.FileProvider
import androidx.core.net.toUri
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.*
import java.io.File
import java.nio.file.Files
import java.nio.file.LinkOption
import java.security.MessageDigest
import java.time.Instant

// Always compare the current signers via signingInfo. Android 10's archive
// parser only collects certificates if GET_SIGNATURES is also requested.
@Suppress("DEPRECATION")
internal fun PackageManager.signedPackages(id: String, apk: File): Pair<PackageInfo, PackageInfo>? {
    val flags = PackageManager.GET_SIGNING_CERTIFICATES or
        (if (Build.VERSION.SDK_INT == 29) PackageManager.GET_SIGNATURES else 0)
    return if (Build.VERSION.SDK_INT >= 33) {
        val typed = PackageManager.PackageInfoFlags.of(flags.toLong())
        getPackageInfo(id, typed) to (getPackageArchiveInfo(apk.path, typed) ?: return null)
    } else {
        getPackageInfo(id, flags) to (getPackageArchiveInfo(apk.path, flags) ?: return null)
    }
}

// Android 17's "Ask every time" reports false even when the installer can
// prompt for one use. Opening Settings first would require persistent access.
internal fun Context.needsInstallSettings() =
    Build.VERSION.SDK_INT < 37 && !packageManager.canRequestPackageInstalls()

internal fun Context.installRequest(apk: File): Intent {
    if (needsInstallSettings()) {
        return Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, ("package:" + packageName).toUri())
    }
    val uri = FileProvider.getUriForFile(this, "$packageName.updates", apk)
    return Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/vnd.android.package-archive")
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
}

/** The self-distributed APK has its own update channel. Neither login nor the
 * selected community can substitute an installer, signing key or origin. */
internal object AppUpdates {
    private const val CHANNEL = "com.chaozj.rble"
    private const val PERIOD = 6 * 60 * 60_000L
    private const val RETRY = 15 * 60_000L
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val enabled get() = !BuildConfig.DEBUG && BuildConfig.APPLICATION_ID == CHANNEL
    private var next = 0L
    private var lastCheck: Long? = null
    private var foreground: Application? = null
    private enum class Prompt { Permission, Installer }
    private var prompt: Prompt? = null
    private var ready by mutableStateOf<Package?>(null)
    var busy by mutableStateOf(false)
        private set
    var status by mutableStateOf("")
        private set
    val label get() = ready?.name
    val required get() = ready?.required == true

    // A community notification only requests an independent check. A hostile
    // server cannot provide a URL or cause a network request per event.
    fun announced() {
        if (!enabled || busy || lastCheck?.let { SystemClock.elapsedRealtime() - it < RETRY } == true) return
        next = 0L
        foreground?.let(::check)
    }

    // Resume schedules a check but rotation and returning from settings do
    // not start another download. A background worker never opens any UI.
    suspend fun monitor(app: Application) {
        if (!enabled) return
        // An unchanged process returning from the system still has the old APK.
        // Preserve the verified download, but never reopen an installer by itself.
        if (ready != null && !busy) when (prompt) {
            Prompt.Permission -> status = if (app.packageManager.canRequestPackageInstalls())
                "已允许安装，请再次确认更新。" else "尚未允许安装，已保留安装包。"
            Prompt.Installer -> status = "未完成更新，已保留安装包。"
            null -> Unit
        }
        prompt = null
        delay(8_000L)
        foreground = app
        try {
            while (currentCoroutineContext().isActive) {
                val left = next - SystemClock.elapsedRealtime()
                if (left <= 0 && !busy) check(app)
                delay((next - SystemClock.elapsedRealtime()).coerceAtLeast(60_000L))
            }
        } finally { foreground = null }
    }

    private data class Package(val file: File, val hash: String, val build: Long, val name: String, val expires: Long, val required: Boolean) {
        fun valid(app: Application): Boolean {
            if (!Files.isRegularFile(file.toPath(), LinkOption.NOFOLLOW_LINKS) || build <= BuildConfig.VERSION_CODE ||
                Instant.now().epochSecond >= expires) return false
            val sha = MessageDigest.getInstance("SHA-256")
            file.inputStream().buffered().use { stream ->
                val buffer = ByteArray(65536)
                while (true) {
                    val n = stream.read(buffer)
                    if (n < 0) break
                    sha.update(buffer, 0, n)
                }
            }
            if (sha.digest().joinToString("") { "%02x".format(it) } != hash) return false
            val (present, incoming) = app.packageManager.signedPackages(app.packageName, file) ?: return false
            val signer = present.signingInfo?.apkContentsSigners?.singleOrNull() ?: return false
            return incoming.packageName == CHANNEL && present.packageName == CHANNEL &&
                incoming.applicationInfo?.minSdkVersion?.let { it <= Build.VERSION.SDK_INT } == true &&
                incoming.longVersionCode == build && build > present.longVersionCode &&
                incoming.signingInfo?.apkContentsSigners?.singleOrNull() == signer
        }
    }

    private fun fetch(app: Application): Pair<String, Package?> {
        val folder = File(app.cacheDir, "RbleUpdates")
        val data = Native.downloadUpdate(folder, app.applicationInfo.sourceDir)
        return when (data.getString("state")) {
            "ready" -> {
                val name = data.getString("file")
                require(File(name).name == name && name.endsWith("-android-arm64.apk"))
                val update = Package(File(folder, name), data.getString("sha256"), data.getLong("build"),
                    data.getString("name"), data.getLong("expires"), data.getBoolean("required"))
                require(update.valid(app))
                "ready" to update
            }
            "current" -> "current" to null
            "offline" -> "offline" to null
            "storage" -> "storage" to null
            "stale" -> "stale" to null
            else -> "invalid" to null
        }
    }

    fun check(app: Application) {
        if (busy) return
        if (!enabled) {
            status = "本地测试构建不检查公开更新。"
            return
        }
        busy = true
        status = "正在检查并下载更新…"
        lastCheck = SystemClock.elapsedRealtime()
        next = SystemClock.elapsedRealtime() + RETRY
        Native.command("lifecycle", "state" to "update_started")
        scope.launch {
            val (state, update) = withContext(Dispatchers.IO) {
                runCatching { fetch(app) }.getOrDefault("invalid" to null)
            }
            if (state != "offline") ready = update
            val valid = state == "ready" || state == "current"
            next = SystemClock.elapsedRealtime() + if (valid) PERIOD else RETRY
            busy = false
            status = when (state) {
                "current" -> "已是最新版本。"
                "ready" -> "安装包已验证。"
                "offline" -> "网络不可用，稍后将自动重试。"
                "storage" -> "请检查手机存储空间。"
                "stale" -> "版本信息已过期，请检查系统时间。"
                else -> "更新验证失败，已保留当前版本。"
            }
            Native.command("lifecycle", "state" to if (valid) "update_verified" else "update_failed")
        }
    }

    private fun blocker() = when {
        Calls.current.inCall -> "请先结束通话。"
        Calls.current.busy || ChannelFiles.busy || MediaFiles.busy || MediaFiles.checkingCache ||
            MediaFiles.opening != null || MediaFiles.forwarding != null -> "请先完成当前操作。"
        MediaFiles.hasDrafts -> "请先处理各频道的草稿。"
        else -> null
    }

    fun install(activity: MainActivity) {
        val update = ready ?: return
        if (busy) return
        blocker()?.let { status = it; return }
        val app = activity.application
        busy = true
        status = "正在复核安装包…"
        activity.lifecycleScope.launch {
            try {
                val ok = withContext(Dispatchers.IO) { runCatching { update.valid(app) }.getOrDefault(false) }
                if (!ok) {
                    ready = null
                    next = 0
                    status = "安装包失效，请重新检查更新。"
                    return@launch
                }
                if (!activity.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) {
                    status = "请返回 Rble 后重新确认安装。"
                    return@launch
                }
                blocker()?.let { status = it; return@launch }
                val request = app.installRequest(update.file)
                activity.startActivity(request)
                if (request.action == Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES) {
                    prompt = Prompt.Permission
                    status = "请在系统设置允许安装，返回后再次点安装更新。"
                } else {
                    prompt = Prompt.Installer
                    status = "请在系统安装器中确认。"
                }
            } catch (_: RuntimeException) {
                status = "无法启动系统安装器，请检查安装权限。"
            } finally {
                busy = false
            }
        }
    }
}

@Composable
internal fun UpdateButton(editing: Boolean = false) {
    val activity = LocalActivity.current as? MainActivity ?: return
    val name = AppUpdates.label
    var confirm by remember { mutableStateOf(false) }
    TextButton(enabled = !AppUpdates.busy, onClick = {
        if (name == null) AppUpdates.check(activity.application) else confirm = true
    }) { Text(if (name == null) "检查更新" else "安装更新 · " + name) }
    if (AppUpdates.status.isNotBlank()) Small(AppUpdates.status)
    if (confirm && name != null) {
        val settings = activity.needsInstallSettings()
        AlertDialog(onDismissRequest = { confirm = false },
            title = { Text(if (settings) "允许安装更新？" else "安装 Rble 更新？") },
            text = { Text(when {
                editing -> "请先完成登录或清空表单。"
                settings -> "需要在系统设置允许 Rble 安装应用。返回后请再次确认安装。"
                Build.VERSION.SDK_INT >= 37 && !activity.packageManager.canRequestPackageInstalls() ->
                    "系统询问安装权限时可选「仅这一次」。更新完成后请重新打开 Rble。"
                else -> "系统将打开安装器，更新完成后请重新打开 Rble。"
            }) },
            confirmButton = { TextButton(enabled = !editing && !AppUpdates.busy, onClick = {
                confirm = false
                AppUpdates.install(activity)
            }) { Text(if (settings) "打开设置" else "安装更新") } },
            dismissButton = { TextButton(onClick = { confirm = false }) { Text("取消") } })
    }
}
