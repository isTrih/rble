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

    fun initialize(application: Application) { app = application; MediaFiles.initialize(application); ChannelFiles.initialize(application) }
    fun toggleAway() {
        val me = current.account ?: return
        if (!current.changingStatus && Native.command("away", "away" to !me.away)) {
            state.value = current.copy(changingStatus = true)
        }
    }
    fun hasMic() = app.checkSelfPermission(RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
    fun mention(state: CallState, dest: Destination, message: Long) = MentionAlerts.post(app, state, dest, message)
    fun notice(message: String) { state.value = current.copy(notice = message, noticeOnPage = false) }

    fun output(route: CallRoute) {
        if (current.inCall) state.value = current.copy(route = route)
    }

    fun headsetLost() {
        if (!current.inCall || (current.audio.deaf && current.audio.muted)) return
        ptt(false)
        audio(current.audio.copy(deaf = true, muted = true))
        notice("耳机已断开，已暂时静音。")
    }

    fun apply(change: Change) {
        val before = current
        val next = change(before)
        if (next === before) return
        if (next.inCall && !requested) return
        if (before.account?.id != next.account?.id) {
            if (before.account != null) MentionAlerts.clear(app)
            MemberCards.dismiss()
            Recipients.clear()
            MediaFiles.clear(true)
            ChannelFiles.reset()
        } else if (before.selection != next.selection) {
            MediaFiles.switch(null, next.selection)
        } else if (before.places !== next.places && next.selected?.mode == "voice_only" && before.selected?.mode != "voice_only") {
            MediaFiles.clear(false)
        }
        if (before.account?.id != next.account?.id || before.account?.permissions != next.account?.permissions ||
            before.account?.roles != next.account?.roles) AdminRequests.clear()
        if (before.places !== next.places) MediaFiles.restrict(next.places.orEmpty())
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
        if (channel != null && current.places?.none { it.id == channel && it.join && !it.forum } == true) return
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
        instance.startRouting()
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
        state.value = current.voice("offline", null, 0)
        stopService()
    }

    fun tune(next: VoiceTuning) {
        if (Native.command("tune", "tuning" to next.json())) {
            state.value = current.copy(audio = current.audio.copy(tuning = next))
        }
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
        if (current.inCall) {
            service?.routing?.refresh()
            Native.command("wake_voice")
        }
    }

    fun ptt(down: Boolean) { Native.command("press", "down" to down) }

    fun history(user: Long?, append: Boolean = false) {
        if (user != null && current.account?.id != user && current.account?.has(18) != true) return
        if (append) {
            if (user == null || user != current.historyTarget || !current.moreHistory) return
            val cursor = current.history.lastOrNull()?.id ?: return
            Native.command("history", "user_id" to user, "cursor" to cursor)
        } else {
            state.value = current.copy(historyTarget = user, history = emptyList(), moreHistory = false)
            if (user != null) Native.command("history", "user_id" to user)
        }
    }

    fun browse(destination: Destination?): Boolean {
        if (destination != null && current.places?.none { it.destination == destination.copy(topic = null) } != false) return false
        if (destination == current.selection && current.chat != null) return true
        if (!Native.command("browse", "destination" to destination?.json())) return false
        MediaFiles.switch(current.selection, destination)
        state.value = current.selecting(destination)
        return true
    }

    fun consumePosition(position: MessagePosition) {
        if (current.messagePosition === position) state.value = current.copy(messagePosition = null)
    }

    fun rememberReading(page: Chat, id: Long?, offset: Int) {
        val old = current.reading
        if (old?.id == id && (old == null || old.offset == offset)) return
        val mark = id?.let { ReadingPosition(it, offset, old?.latest ?: page.messages.lastOrNull()?.id ?: return) }
        if (chat(page, obj("kind" to "remember", "id" to id, "offset" to offset))) {
            state.value = current.copy(reading = mark)
        }
    }

    fun chat(page: Chat, action: JSONObject): Boolean {
        if (current.chat?.destination != page.destination || current.selection != page.destination) return false
        return Native.command("chat", "request" to page.destination.json().put("action", action))
    }
}
