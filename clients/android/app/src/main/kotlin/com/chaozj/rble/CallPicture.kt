package com.chaozj.rble

import android.app.PendingIntent
import android.app.PictureInPictureParams
import android.app.RemoteAction
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.drawable.Icon
import android.util.Rational
import android.graphics.Color
import android.graphics.Typeface
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.TextView
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.core.content.edit

/** The system manages window placement. Audio belongs to VoiceService even
 * if the user closes the picture or disables PiP in system settings. */
internal class CallPicture(private val activity: MainActivity) {
    private val prefs = activity.getSharedPreferences("call-view", Context.MODE_PRIVATE)
    val supported = activity.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)
    var enabled by mutableStateOf(prefs.getBoolean("auto-enter", true))
        private set

    fun enable(value: Boolean) {
        enabled = value
        prefs.edit { putBoolean("auto-enter", value) }
    }

    private fun action(icon: Int, label: String, op: String): RemoteAction {
        val intent = Intent(activity, VoiceService::class.java).setAction(op)
        return RemoteAction(Icon.createWithResource(activity, icon), label, label,
            PendingIntent.getService(activity, 0, intent, PendingIntent.FLAG_IMMUTABLE))
    }

    fun refresh(state: CallState) {
        if (!supported || activity.isFinishing) return
        val active = state.room != null && state.phase == "connected"
        val buttons = buildList {
            if (active && !state.audio.muted) add(action(R.drawable.ic_mic_off, "闭麦", VoiceService.MUTE))
            if (state.inCall) add(action(R.drawable.ic_phone_off, "离开语音", VoiceService.LEAVE))
        }
        runCatching {
            activity.setPictureInPictureParams(PictureInPictureParams.Builder()
                .setTitle(state.room?.title ?: "Rble")
                .setAspectRatio(Rational(16, 9))
                .setSeamlessResizeEnabled(false)
                .setAutoEnterEnabled(enabled && active)
                .setActions(buttons)
                .build())
        }
    }
}

/** PiP can arrive after the host composition's frame clock is paused. This
 * view is projected directly from the live call, including during that gap. */
internal class CompactCall(context: Context) : LinearLayout(context) {
    private val title = TextView(context)
    private val detail = TextView(context)
    init {
        orientation = VERTICAL
        gravity = Gravity.CENTER
        visibility = View.GONE
        setBackgroundColor(Color.rgb(31, 40, 69))
        val inset = (14 * resources.displayMetrics.density).toInt()
        setPadding(inset, 0, inset, 0)
        for (label in listOf(title, detail)) {
            label.maxLines = 1
            label.ellipsize = TextUtils.TruncateAt.END
            label.gravity = Gravity.CENTER
            addView(label, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
        }
        title.setTextColor(Color.WHITE)
        title.textSize = 17f
        title.setTypeface(null, Typeface.BOLD)
        detail.setTextColor(Color.rgb(210, 220, 255))
        detail.textSize = 12f
    }

    fun show(state: CallState) {
        val room = state.room
        val name = room?.title ?: "Rble"
        val mic = if (state.audio.muted) "已闭麦" else if (state.audio.ptt) "按住说话" else "麦克风开启"
        val text = if (room != null && state.phase == "connected") {
            room.people.size.toString() + " 人 · " + clock(state.joinedAt) + " 加入"
        } else state.phaseText
        if (title.text != name) title.text = name
        if (detail.text != text) detail.text = text
        contentDescription = "$name · $text · $mic"
        detail.setTextColor(if (state.speaking.isEmpty()) Color.rgb(210, 220, 255) else Color.rgb(119, 237, 199))
    }
}
