package com.chaozj.rble

import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Handler
import java.util.concurrent.Executor

// Android device IDs are transient. They never leave the running call.
internal data class CallDevice(val id: Int, val type: Int) {
    val speaker get() = type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER
    val accessory get() = !speaker && type != AudioDeviceInfo.TYPE_BUILTIN_EARPIECE
    val name get() = when (type) {
        AudioDeviceInfo.TYPE_BUILTIN_SPEAKER -> "扬声器"
        AudioDeviceInfo.TYPE_BUILTIN_EARPIECE -> "听筒"
        AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP -> "蓝牙耳机"
        AudioDeviceInfo.TYPE_BLE_SPEAKER -> "蓝牙音箱"
        AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET -> "有线耳机"
        AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_DEVICE -> "USB 音频"
        AudioDeviceInfo.TYPE_HEARING_AID -> "助听器"
        else -> "外接设备"
    }
}

internal data class CallRoute(
    val actual: CallDevice? = null,
    val choices: List<CallDevice> = emptyList(),
    val pending: Int? = null,
) {
    // Preserve a connected headset. With no accessory, override Android's
    // built-in receiver default, including on listen-only joins.
    fun preferred(): CallDevice? = actual?.takeIf { it.accessory && it in choices }
        ?: choices.firstOrNull { it.accessory } ?: choices.firstOrNull { it.speaker } ?: actual
}

internal fun AudioDeviceInfo.callDevice() = CallDevice(id, type)

/** All actions and Android callbacks run on the foreground service main looper.
 * setCommunicationDevice only accepts a request. The reported route may change
 * later, or a call with higher priority may keep a different device. */
internal class CallRouting(
    private val audio: AudioManager,
    private val handler: Handler,
    private val main: Executor,
    private val service: VoiceService,
) {
    private var listening = false
    private var requested: Int? = null
    private var last: CallRoute = CallRoute()
    private val active get() = listening && Calls.service === service
    private val timeout = Runnable {
        if (active && requested != null) {
            refresh()
            if (requested != null) {
                requested = null
                refresh()
                Calls.notice("系统未切换输出，请检查设备。")
            }
        }
    }
    private val changes = AudioManager.OnCommunicationDeviceChangedListener { refresh() }
    private val devices = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) {
            if (!active) return
            val before = last.choices
            refresh()
            // The initial callback contains all devices, not just new ones.
            val connected = last.choices.firstOrNull { it.accessory && it !in before && added.any { d -> d.id == it.id } }
            if (connected != null && last.actual?.accessory != true) select(connected.id)
        }

        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) {
            if (!active) return
            val lost = last.actual?.let { old -> old.accessory && removed.any { it.id == old.id } } == true
            if (lost) Calls.headsetLost()
            refresh()
            if (lost) last.preferred()?.let { select(it.id) }
        }
    }

    fun start() {
        if (listening || Calls.service !== service) return
        listening = true
        audio.addOnCommunicationDeviceChangedListener(main, changes)
        audio.registerAudioDeviceCallback(devices, handler)
        refresh()
        last.preferred()?.let { select(it.id) }
    }

    fun select(id: Int) {
        if (!active) return
        val target = audio.availableCommunicationDevices.firstOrNull { it.id == id }
        handler.removeCallbacks(timeout)
        requested = null
        if (target == null || !runCatching { audio.setCommunicationDevice(target) }.getOrDefault(false)) {
            Calls.notice("当前输出设备不可用。")
        } else {
            requested = id
            handler.postDelayed(timeout, 3000)
        }
        refresh()
    }

    fun refresh() {
        if (!active) return
        val actual = audio.communicationDevice?.callDevice()
        val available = audio.availableCommunicationDevices.map { it.callDevice() }
        if (actual?.id == requested) {
            requested = null
            handler.removeCallbacks(timeout)
        }
        val before = last.actual
        val route = CallRoute(actual, available, requested)
        if (last == route) return
        last = route
        if (before?.accessory == true && before !in available) Calls.headsetLost()
        Calls.output(route)
        if (before != null && actual != null && before != actual && Calls.current.room != null) {
            Calls.ptt(false)
            Native.command("reopen_audio")
        }
    }

    fun stop() {
        if (!listening) return
        listening = false
        handler.removeCallbacks(timeout)
        requested = null
        audio.removeOnCommunicationDeviceChangedListener(changes)
        audio.unregisterAudioDeviceCallback(devices)
        audio.clearCommunicationDevice()
        last = CallRoute()
        if (Calls.service === service) Calls.output(last)
    }
}
