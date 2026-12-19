package com.chaozj.rble

import android.Manifest.permission.RECORD_AUDIO
import android.app.Application
import android.content.Intent
import android.content.pm.PackageManager
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject

/** Main-thread control plane. Mute and PTT use Rust's immediate voice path. */
internal object Calls {
    private lateinit var app: Application
    private val state = MutableStateFlow(CallState())
    val flow = state.asStateFlow()
    val current get() = state.value
    var service: VoiceService? = null
    private var requested = false

    fun initialize(application: Application) { app = application; MediaFiles.initialize(application) }
    fun hasMic() = app.checkSelfPermission(RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
    fun notice(message: String) { state.value = current.copy(notice = message) }

    fun apply(change: Change) {
        val before = current
        val next = change(before)
        if (next.inCall && !requested) return
        if (before.account?.id != next.account?.id || before.chat?.instance != next.chat?.instance) {
            MediaFiles.clear(before.account?.id != next.account?.id)
        }
        state.value = next
        if (!next.audio.muted && !hasMic()) audio(next.audio.copy(muted = true))
        if ((before.inCall && !next.inCall) || (before.account != null && next.account == null)) {
            requested = false
            stopService()
        } else if (next.inCall) {
            service?.refresh(current)
        }
    }

    fun join(channel: Long? = null) {
        if (current.account == null) return
        if (requested && service != null) {
            Native.command("join", "channel" to channel)
            return
        }
        if (requested) return
        requested = true
        if (!hasMic() && !current.audio.muted) audio(current.audio.copy(muted = true))
        state.value = current.copy(phase = "connecting")
        try {
            val intent = Intent(app, VoiceService::class.java).setAction(VoiceService.START)
            if (channel != null) intent.putExtra("channel", channel)
            app.startForegroundService(intent)
        } catch (_: RuntimeException) {
            failedStart()
        }
    }

    fun started(instance: VoiceService, channel: Long?) {
        if (!requested || current.account == null) {
            instance.stopSelf()
            return
        }
        service = instance
        if (!Native.command("join", "channel" to channel)) failedStart()
    }

    fun failedStart() {
        leave()
        notice("通话服务无法启动，请在应用前台重新连接。")
    }

    private fun stopService() {
        service?.stopSelf()
        service = null
    }

    fun leave() {
        requested = false
        Native.command("leave")
        MediaFiles.clear(false)
        state.value = current.copy(phase = "offline", room = null, chat = null, joinedAt = 0,
            speaking = emptySet(), inputFailed = false, outputFailed = false, diagnostics = "")
        stopService()
    }

    fun audio(options: AudioOptions) {
        if ((!options.muted && current.audio.muted || !options.deaf && current.audio.deaf) &&
            current.inCall && service?.ensureFocus() != true) {
            notice("音频正在被其他应用占用，请稍后重试。")
            return
        }
        if (!options.muted && (!hasMic() || (current.inCall && service?.enableMic() != true))) {
            notice("请在应用前台允许麦克风访问。")
            return
        }
        if (Native.command("audio", "options" to options.json())) {
            state.value = current.copy(audio = options)
            service?.refresh(current)
        }
    }

    fun foreground() {
        if (!hasMic() && !current.audio.muted) audio(current.audio.copy(muted = true))
        if (current.inCall) Native.command("wake_voice")
    }

    fun ptt(down: Boolean) { Native.command("press", "down" to down) }

    fun chat(page: Chat, action: JSONObject): Boolean {
        if (current.chat?.instance != page.instance || current.phase != "connected") return false
        return Native.command("chat", "request" to obj(
            "channel" to page.channel, "instance" to page.instance, "action" to action))
    }
}
