package com.chaozj.rble

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.IBinder
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import androidx.core.content.ContextCompat

/** Exists only during an explicitly joined voice session. No silent playback. */
class VoiceService : Service() {
    companion object {
        const val START = "com.chaozj.rble.START"
        internal const val LEAVE = "com.chaozj.rble.LEAVE"
        internal const val MUTE = "com.chaozj.rble.MUTE"
        private const val CHANNEL = "voice"
        private const val NOTIFICATION = 41
        private const val LEASE_MS = 10 * 60_000L
    }

    private val notifications by lazy { getSystemService(NotificationManager::class.java) }
    private val audio by lazy { getSystemService(AudioManager::class.java) }
    private var wake: PowerManager.WakeLock? = null
    private val handler = Handler(Looper.getMainLooper())
    // An active conversation may outlive the lease. Renew on the service's
    // main thread only while the call is active. Bound a stalled acquisition.
    private val keepAwake = object : Runnable {
        override fun run() {
            if (!activated || !Calls.current.inCall) return
            wake?.acquire(LEASE_MS)
            handler.postDelayed(this, LEASE_MS - 60_000L)
        }
    }
    internal val routing by lazy { CallRouting(audio, handler, this) }
    private var recording = false
    private var activated = false
    private var hasFocus = false
    private var last: Summary? = null
    private data class Summary(val name: String, val people: Int, val time: Long, val phase: String, val muted: Boolean)
    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
        .setAudioAttributes(AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
        .setOnAudioFocusChangeListener { change ->
            if (Calls.service !== this) return@setOnAudioFocusChangeListener
            when (change) {
                AudioManager.AUDIOFOCUS_LOSS, AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                    hasFocus = false
                    Calls.ptt(false)
                    Calls.audio(Calls.current.audio.copy(muted = true, deaf = true))
                    routing.stop()
                    if (audio.mode == AudioManager.MODE_IN_COMMUNICATION) audio.mode = AudioManager.MODE_NORMAL
                    Calls.notice("通话被打断，已闭麦并暂停收听。")
                }
                AudioManager.AUDIOFOCUS_GAIN -> {
                    hasFocus = true
                    startRouting()
                    Native.command("wake_voice")
                }
            }
        }.build()

    private val route = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            if (intent?.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY && Calls.service === this@VoiceService) {
                Calls.headsetLost()
            }
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        notifications.createNotificationChannel(NotificationChannel(CHANNEL, "语音通话", NotificationManager.IMPORTANCE_LOW)
            .apply { setSound(null, null); setShowBadge(false) })
        ContextCompat.registerReceiver(this, route, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY),
            ContextCompat.RECEIVER_NOT_EXPORTED)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            START -> try {
                val state = Calls.current
                recording = !state.audio.muted && Calls.hasMic()
                foreground(state)
                if (!activated) {
                    activated = true
                    if (!ensureFocus()) {
                        Calls.audio(state.audio.copy(deaf = true, muted = true))
                        Calls.notice("音频正在被其他应用占用，已闭麦并暂停收听。")
                    }
                    wake = getSystemService(PowerManager::class.java)
                        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Rble:Voice")
                        .apply { setReferenceCounted(false) }
                    keepAwake.run()
                }
                Calls.started(this, intent.getLongExtra("channel", -1).takeIf { it >= 0 })
                refresh(Calls.current)
            } catch (_: RuntimeException) {
                Calls.failedStart()
                stopSelf()
            }
            LEAVE -> { Calls.leave(); stopSelf() }
            MUTE -> if (Calls.service === this) Calls.audio(Calls.current.audio.copy(muted = true)) else stopSelf()
            else -> stopSelf()
        }
        return START_NOT_STICKY
    }

    internal fun ensureFocus(): Boolean {
        if (hasFocus) return true
        if (audio.requestAudioFocus(focus) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) return false
        hasFocus = true
        startRouting()
        return true
    }

    internal fun startRouting() {
        if (hasFocus && Calls.service === this) {
            audio.mode = AudioManager.MODE_IN_COMMUNICATION
            routing.start()
        }
    }

    internal fun enableMic(): Boolean {
        if (recording) return true
        if (!Calls.hasMic()) return false
        recording = true
        return try {
            foreground(Calls.current)
            true
        } catch (_: RuntimeException) {
            recording = false
            false
        }
    }

    private fun foreground(state: CallState) {
        val kind = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK or
            (if (Build.VERSION.SDK_INT >= 30 && recording) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0)
        val summary = snapshot(state)
        startForeground(NOTIFICATION, notification(summary), kind)
        last = summary
    }

    private fun snapshot(state: CallState) = Summary(state.room?.title ?: "Rble", state.room?.people?.size ?: 0,
        state.joinedAt, state.phase, state.audio.muted)

    internal fun refresh(state: CallState) {
        val summary = snapshot(state)
        if (!state.inCall || summary == last) return
        if (state.audio.muted && recording) {
            recording = false
            runCatching { foreground(state) }
        } else {
            notifications.notify(NOTIFICATION, notification(summary))
            last = summary
        }
    }

    private fun action(label: String, op: String): Notification.Action {
        val command = Intent(this, VoiceService::class.java).setAction(op)
        val pending = PendingIntent.getService(this, 0, command, PendingIntent.FLAG_IMMUTABLE)
        return Notification.Action.Builder(null, label, pending).build()
    }

    private fun notification(s: Summary): Notification {
        val pending = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP), PendingIntent.FLAG_IMMUTABLE)
        val subtitle = when (s.phase) {
            "connected" -> "${s.people} 人 · " + if (s.muted) "麦克风已关闭" else "麦克风已开启"
            "reconnecting" -> "正在重连"
            else -> "正在连接"
        }
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_voice).setContentTitle(s.name).setContentText(subtitle)
            .setContentIntent(pending).setOngoing(true).setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_CALL).setVisibility(Notification.VISIBILITY_PRIVATE)
            .apply {
                if (Build.VERSION.SDK_INT >= 31) setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
                if (s.time > 0) setWhen(s.time).setUsesChronometer(true).setShowWhen(true)
                if (!s.muted) addAction(action("闭麦", MUTE))
            }
            .addAction(action("离开", LEAVE)).build()
    }

    override fun onDestroy() {
        if (Calls.service === this) {
            Calls.service = null
            Calls.leave()
        }
        unregisterReceiver(route)
        handler.removeCallbacks(keepAwake)
        wake?.let { if (it.isHeld) it.release() }
        if (activated) {
            routing.stop()
            audio.abandonAudioFocusRequest(focus)
            if (audio.mode == AudioManager.MODE_IN_COMMUNICATION) audio.mode = AudioManager.MODE_NORMAL
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }
}
