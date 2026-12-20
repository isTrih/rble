package com.chaozj.rble

import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioManager
import androidx.compose.runtime.*

internal data class CheckReading(val ok: Boolean, val text: String)
internal data class CheckReport(val accounts: CheckReading, val voice: CheckReading, val udp: CheckReading?)
internal data class CheckSample(val phase: String, val progress: Int, val level: Int)

/** Only a signed-out, visible dialog may start a check. All callbacks run on
 * main. Rust keeps the three-second Opus clip in memory and owns cancellation. */
internal object DeviceCheck {
    enum class Mode { Idle, Network, Permission, Audio }
    var mode by mutableStateOf(Mode.Idle)
        private set
    var report by mutableStateOf<CheckReport?>(null)
        private set
    var sample by mutableStateOf<CheckSample?>(null)
        private set
    var status by mutableStateOf("")
        private set
    var denied by mutableStateOf(false)
        private set
    var request = 0
        private set
    private var session: CheckAudio? = null
    private val allowed get() = Calls.current.run { ready && !busy && account == null && !inCall } && Calls.service == null

    private fun begin(next: Mode): Boolean {
        if (mode != Mode.Idle || !allowed) return false
        request = if (request == Int.MAX_VALUE) 1 else request + 1
        mode = next
        return true
    }

    fun network(host: String) {
        if (!begin(Mode.Network)) return
        report = null
        if (!Native.command("check_connection", "request" to request, "host" to host)) stop("无法开始检测，请重试")
    }

    fun report(id: Int, value: CheckReport) {
        if (mode != Mode.Network || id != request) return
        report = value
        mode = Mode.Idle
    }

    fun record() {
        if (!begin(Mode.Permission)) return
        status = "正在准备麦克风…"
        denied = false
    }

    fun permission(id: Int, granted: Boolean, manager: AudioManager, denoise: Boolean) {
        if (mode != Mode.Permission || id != request) return
        if (!granted || !Calls.hasMic()) {
            denied = true
            stop("请在系统设置中允许麦克风权限")
            return
        }
        if (!allowed) return stop()
        val audio = CheckAudio(manager) {
            if (mode == Mode.Audio && id == request) stop("试音已中断，请重新开始")
        }
        if (!audio.open()) return stop("设备正忙，请稍后试音")
        session = audio
        mode = Mode.Audio
        if (!Native.command("check_sound", "request" to id, "denoise" to denoise)) stop("无法开始试音，请重试")
    }

    fun sample(id: Int, value: CheckSample) {
        if (mode != Mode.Audio || id != request) return
        when (value.phase) {
            "recording", "playing" -> {
                if (sample?.phase != value.phase) {
                    status = if (value.phase == "playing") {
                        session?.outputName()?.let { "正在回放 · $it" } ?: "正在回放"
                    } else "正在录音"
                }
                sample = value
            }
            "complete" -> stop("回放完成")
            "quiet" -> stop("声音较轻，请靠近麦克风重试")
            "input_error" -> stop("请检查麦克风和系统权限")
            "output_error" -> stop("请检查扬声器或耳机")
            "timeout" -> stop("设备响应超时，请重试")
            else -> stop("音频处理失败，请重试")
        }
    }

    fun stop(message: String? = null) {
        val previous = mode
        if (previous == Mode.Idle) return
        if (previous != Mode.Permission) Native.command("cancel_check")
        session?.close()
        session = null
        sample = null
        if (previous != Mode.Network || message != null) status = message ?: "已停止"
        mode = Mode.Idle
    }

    fun clear() {
        stop()
        status = ""
        denied = false
        report = null
    }
}

// The check has no service, notification, wake lock or session. Follow the
// same headset/speaker preference as calls and never resume on a focus gain.
private class CheckAudio(private val audio: AudioManager, interrupt: () -> Unit) {
    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
        .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
        .setOnAudioFocusChangeListener { if (it < 0) interrupt() }
        .build()
    private var output: Int? = null
    // setCommunicationDevice only queues a request. Read the actual route
    // once as playback begins, away from the native audio callback.
    fun outputName() = audio.communicationDevice?.callDevice()?.name

    private val devices = object : AudioDeviceCallback() {
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) {
            if (removed.any { it.id == output }) interrupt()
        }
    }

    fun open(): Boolean {
        if (audio.mode != AudioManager.MODE_NORMAL ||
            audio.requestAudioFocus(focus) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) return false
        val ready = runCatching {
            audio.mode = AudioManager.MODE_IN_COMMUNICATION
            val choices = audio.availableCommunicationDevices
            val preferred = CallRoute(audio.communicationDevice?.callDevice(), choices.map { it.callDevice() }).preferred()
            val target = choices.first { it.id == preferred?.id }
            if (!audio.setCommunicationDevice(target)) return@runCatching false
            output = target.id
            audio.registerAudioDeviceCallback(devices, null)
            true
        }.getOrDefault(false)
        if (!ready) close()
        return ready
    }

    fun close() {
        audio.unregisterAudioDeviceCallback(devices)
        if (output != null) audio.clearCommunicationDevice()
        if (audio.mode == AudioManager.MODE_IN_COMMUNICATION) audio.mode = AudioManager.MODE_NORMAL
        audio.abandonAudioFocusRequest(focus)
    }
}
