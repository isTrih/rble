package com.chaozj.rble

import android.Manifest
import android.app.Application
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

internal object MentionAlerts {
    private const val CHANNEL = "mentions"
    private const val ACTION = "com.chaozj.rble.MENTION"
    private const val TAG = "rble.mention"
    data class Link(val host: String, val account: Long, val dest: Destination, val message: Long)
    var pending by mutableStateOf<Link?>(null)
        private set

    fun post(app: Application, state: CallState, dest: Destination, message: Long) {
        val id = state.account?.id ?: return
        if (Build.VERSION.SDK_INT >= 33 &&
            app.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            Calls.notice("有人在会话中提到了你")
            return
        }
        val manager = app.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "提及我的消息", NotificationManager.IMPORTANCE_HIGH))
        val target = Intent(app, MainActivity::class.java).apply {
            action = ACTION
            identifier = "$id.$message"
            flags = Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
            putExtra("member", id)
            putExtra("host", state.host)
            putExtra("channel", dest.channel)
            putExtra("instance", dest.instance)
            putExtra("topic", dest.topic ?: 0L)
            putExtra("message", message)
        }
        val tap = PendingIntent.getActivity(app, 0, target, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        // Keep this local and silent during a live call. Never switch the voice audio route.
        val notification = Notification.Builder(app, CHANNEL)
            .setSmallIcon(R.drawable.ic_voice).setContentTitle("Rble")
            .setContentText("有人在会话中提到了你").setContentIntent(tap)
            .setVisibility(Notification.VISIBILITY_PRIVATE).setAutoCancel(true)
            .setCategory(Notification.CATEGORY_MESSAGE)
            .apply { if (state.inCall) setGroup("rble.voice.mentions").setGroupAlertBehavior(Notification.GROUP_ALERT_SUMMARY) }
            .build()
        try { manager.notify(TAG, message.hashCode(), notification) } catch (_: SecurityException) { }
    }

    fun receive(intent: Intent?) {
        if (intent?.action != ACTION) return
        val host = intent.getStringExtra("host") ?: return
        val account = intent.getLongExtra("member", 0)
        val instance = intent.getStringExtra("instance") ?: return
        val channel = intent.getLongExtra("channel", -1)
        val topic = intent.getLongExtra("topic", 0)
        val message = intent.getLongExtra("message", 0)
        if (message <= 0 || account <= 0 || instance.length != 32 || channel < 0 || topic < 0) return
        pending = Link(host, account, Destination(channel, instance, topic.takeIf { it > 0 }), message)
        intent.action = null
    }

    fun consume() { pending = null }
    fun clear(app: Application) {
        consume()
        val manager = app.getSystemService(NotificationManager::class.java)
        manager.activeNotifications.filter { it.tag == TAG }.forEach { manager.cancel(TAG, it.id) }
    }
}
