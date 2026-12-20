package com.chaozj.rble

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat

// The same policy drives the signed-out sound check and an active call.
// Keep API 31 listener types out of classes loaded on Android 10 and 11.
internal interface CommunicationOutput {
    fun snapshot(): CallRoute
    fun select(id: Int): Boolean
    fun watch(context: Context, changed: () -> Unit): () -> Unit
    fun cancelPending() {}
    fun clear()
}

internal fun AudioManager.callOutput(): CommunicationOutput =
    if (Build.VERSION.SDK_INT >= 31) SystemOutput(this) else LegacyOutput(this)

@RequiresApi(31)
private class SystemOutput(private val audio: AudioManager) : CommunicationOutput {
    override fun snapshot() = CallRoute(audio.communicationDevice?.callDevice(),
        audio.availableCommunicationDevices.map { it.callDevice() })

    override fun select(id: Int): Boolean {
        val device = audio.availableCommunicationDevices.firstOrNull { it.id == id } ?: return false
        return audio.setCommunicationDevice(device)
    }

    override fun watch(context: Context, changed: () -> Unit): () -> Unit {
        val listener = AudioManager.OnCommunicationDeviceChangedListener { changed() }
        audio.addOnCommunicationDeviceChangedListener(context.mainExecutor, listener)
        return { audio.removeOnCommunicationDeviceChangedListener(listener) }
    }

    override fun clear() = audio.clearCommunicationDevice()
}

// API 29–30 expose a speaker switch and Bluetooth SCO, not arbitrary device
// selection. The OS chooses the wired/USB path when the speaker is off.
internal fun legacyRoute(
    devices: List<CallDevice>, speakerOn: Boolean, scoOn: Boolean, canStartSco: Boolean = true,
): CallRoute {
    val speaker = devices.firstOrNull { it.speaker }
    val bluetooth = devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO && (scoOn || canStartSco) }
    val wired = devices.firstOrNull {
        when (it.type) {
            AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
            AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_DEVICE,
            AudioDeviceInfo.TYPE_HEARING_AID -> true
            else -> false
        }
    }
    val normal = wired ?: devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE }
    val current = when {
        scoOn && bluetooth != null -> bluetooth
        speakerOn -> speaker
        else -> normal ?: speaker
    }
    return CallRoute(current, listOfNotNull(speaker, normal, bluetooth))
}

@Suppress("DEPRECATION")
private class LegacyOutput(private val audio: AudioManager) : CommunicationOutput {
    private var previousSpeaker: Boolean? = null
    private var startedSco = false
    private var speakerBeforeSco = false

    override fun snapshot() = legacyRoute(
        audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).map { it.callDevice() },
        audio.isSpeakerphoneOn, audio.isBluetoothScoOn, audio.isBluetoothScoAvailableOffCall
    )

    override fun select(id: Int): Boolean {
        val target = snapshot().choices.firstOrNull { it.id == id } ?: return false
        if (previousSpeaker == null) previousSpeaker = audio.isSpeakerphoneOn
        if (target.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO) {
            if (audio.isBluetoothScoOn) return true
            if (!audio.isBluetoothScoAvailableOffCall) return false
            if (!startedSco) {
                speakerBeforeSco = audio.isSpeakerphoneOn
                audio.isSpeakerphoneOn = false
                try {
                    audio.startBluetoothSco()
                    startedSco = true
                } finally {
                    if (!startedSco) audio.isSpeakerphoneOn = speakerBeforeSco
                }
            }
        } else {
            stopSco()
            audio.isSpeakerphoneOn = target.speaker
        }
        return true
    }

    override fun watch(context: Context, changed: () -> Unit): () -> Unit {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) = changed()
        }
        val actions = IntentFilter(AudioManager.ACTION_SPEAKERPHONE_STATE_CHANGED).apply {
            addAction(AudioManager.ACTION_SCO_AUDIO_STATE_UPDATED)
        }
        ContextCompat.registerReceiver(context, receiver, actions, ContextCompat.RECEIVER_NOT_EXPORTED)
        return { context.unregisterReceiver(receiver) }
    }

    private fun stopSco() {
        if (startedSco) {
            startedSco = false
            audio.stopBluetoothSco()
        }
    }

    override fun cancelPending() {
        if (startedSco && !audio.isBluetoothScoOn) {
            stopSco()
            audio.isSpeakerphoneOn = speakerBeforeSco
        }
    }

    override fun clear() {
        stopSco()
        if (audio.mode == AudioManager.MODE_IN_COMMUNICATION) previousSpeaker?.let { audio.isSpeakerphoneOn = it }
        previousSpeaker = null
    }
}
