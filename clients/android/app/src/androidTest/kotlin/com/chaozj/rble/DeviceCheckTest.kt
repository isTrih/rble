package com.chaozj.rble

import android.accessibilityservice.AccessibilityServiceInfo
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Build
import android.view.accessibility.AccessibilityNodeInfo
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.lifecycle.Lifecycle
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import org.junit.Before
import org.junit.Rule
import org.junit.Test

/** Only in the disposable ARM64 lab, with the debug CA and no host audio. */
class DeviceCheckTest {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()
    private val app get() = InstrumentationRegistry.getInstrumentation().targetContext
    private val manager get() = app.getSystemService(AudioManager::class.java)
    private val checkup = DeviceCheck

    @Before fun open() {
        check(BuildConfig.DEBUG && File(app.noBackupFilesDir, "loopback.pem").isFile)
        compose.waitUntil(8000) { Calls.current.run { ready && host == "10.0.2.2" && !busy && account == null } }
        icon("关于 Rble")
        compose.onNodeWithText("隐私与数据使用 ↗").assertExists()
        compose.onNodeWithText("关闭").performClick()
        icon("连接与声音")
        compose.onNodeWithText("本地试音").assertExists()
        check(checkup.mode == DeviceCheck.Mode.Idle && checkup.report == null)
    }

    private fun icon(label: String) = compose.onNodeWithContentDescription(label).assertIsEnabled().performClick()
    private fun click(label: String) = compose.onNodeWithText(label).assertIsEnabled().performScrollTo().performClick()
    private fun start() = compose.onNodeWithText("录 3 秒并回放").assertIsEnabled().performClick()
    private fun idle() {
        compose.waitUntil(5000) { checkup.mode == DeviceCheck.Mode.Idle && manager.mode == AudioManager.MODE_NORMAL }
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            check(checkup.mode == DeviceCheck.Mode.Idle && checkup.sample == null)
            check(!Calls.current.inCall && Calls.current.account == null && Calls.service == null)
        }
    }

    // Only the isolated AOSP image, signed-out debug app and mic request
    // reach here. Match the system permission control, never a coordinate.
    private fun microphonePrompt(allow: Boolean) {
        val ui = InstrumentationRegistry.getInstrumentation().uiAutomation
        val original = ui.serviceInfo
        val button = if (allow) "permission_allow_button" else "permission_deny_button"
        // Google images may host the AOSP resource IDs in a Google package.
        val controllers = setOf("com.android.permissioncontroller", "com.google.android.permissioncontroller")
        try {
            ui.serviceInfo = ui.serviceInfo.apply { flags = flags or AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS }
            compose.waitUntil(8000) {
                if (!allow && checkup.denied) return@waitUntil true
                val root = ui.rootInActiveWindow ?: return@waitUntil false
                root.packageName?.toString() in controllers && controllers.any { namespace ->
                    root.findAccessibilityNodeInfosByViewId("$namespace:id/$button")
                        .singleOrNull { it.isVisibleToUser && it.isEnabled }
                        ?.performAction(AccessibilityNodeInfo.ACTION_CLICK) == true
                }
            }
        } finally { ui.serviceInfo = original }
    }

    @Test fun deniedMicrophoneStillAllowsNetworkChecks() {
        check(!Calls.hasMic())
        start()
        if (Build.VERSION.SDK_INT < 34) microphonePrompt(allow = false)
        compose.waitUntil(5000) { checkup.denied }
        idle()
        compose.onNodeWithText("前往应用设置").assertExists()
        val old = checkup.request
        click("检测连接")
        compose.waitUntil(9000) { checkup.report != null }
        idle()
        val result = checkNotNull(checkup.report)
        check(result.accounts.ok && result.voice.ok && result.udp?.ok == true)
        compose.runOnIdle {
            checkup.permission(old, true, manager, true)
            check(checkup.mode == DeviceCheck.Mode.Idle)
            checkup.network("invalid/address")
        }
        compose.waitUntil(3000) { checkup.mode == DeviceCheck.Mode.Idle }
        compose.onNodeWithText("已跳过").assertExists()
        check(checkup.report?.accounts?.ok == false && checkup.report?.voice?.ok == false)
        compose.runOnIdle {
            checkup.network("10.0.2.2")
            val cancelled = checkup.request
            checkup.stop()
            checkup.report(cancelled, result)
            check(checkup.report == null)
        }
        idle()
        icon("关闭检测")
        compose.onNodeWithText("使用邀请码注册").assertIsEnabled()
    }

    @Test fun signedOutPlaybackRespectsCancellationAndInterruption() {
        val requestAgain = Build.VERSION.SDK_INT == 29
        check(Calls.hasMic() != requestAgain)
        icon("检测说明")
        compose.onNodeWithText("知道了").performClick()
        click("检测连接")
        compose.waitUntil(9000) { checkup.report != null }
        val result = checkNotNull(checkup.report)
        check(result.accounts.ok && result.voice.ok && result.udp?.ok == true)
        val old = checkup.request
        start()
        if (requestAgain) microphonePrompt(allow = true)
        compose.waitUntil(5000) { checkup.sample?.phase == "recording" }
        check(Calls.hasMic())
        val recording = checkup.request
        check(!Calls.current.inCall && Calls.service == null)
        // The recorder uses a real clock. Waiting for Compose and the GPU to
        // settle first can let a short capture finish on a busy simulator.
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            check(checkup.mode == DeviceCheck.Mode.Audio)
            checkup.report(old, result.copy(udp = null))
            checkup.sample(old, CheckSample("complete", 100, 0))
            check(checkup.report == result && checkup.mode == DeviceCheck.Mode.Audio)
        }
        compose.onNodeWithContentDescription("试音降噪").assertIsNotEnabled()
        compose.onNodeWithText("重新检测").assertIsNotEnabled()
        compose.waitUntil(4000) { checkup.sample?.phase == "playing" }
        @Suppress("DEPRECATION")
        if (Build.VERSION.SDK_INT >= 31) check(manager.communicationDevice?.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
        else check(manager.isSpeakerphoneOn && !manager.isBluetoothScoOn)
        compose.onNodeWithText("正在回放 · 扬声器").assertExists()
        idle()
        check(checkup.status == "回放完成" || checkup.status.startsWith("声音较轻"))
        compose.onNodeWithContentDescription("试音降噪").assertIsOn().performClick().assertIsOff()
        start()
        compose.waitUntil(5000) { checkup.sample?.phase == "recording" }
        compose.runOnIdle { checkup.sample(recording, CheckSample("quiet", 100, 0)) }
        compose.onNodeWithText("停止").performClick()
        idle()
        check(checkup.status == "已停止")
        start()
        compose.waitUntil(5000) { checkup.sample?.phase == "recording" }
        compose.activityRule.scenario.moveToState(Lifecycle.State.CREATED)
        idle()
        compose.activityRule.scenario.moveToState(Lifecycle.State.RESUMED)
        compose.onNodeWithText("录 3 秒并回放").assertIsEnabled()
        // A second focus owner interrupts capture. Giving focus back must not
        // restart a recording, even when the UI is still in the foreground.
        val other = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
            .setOnAudioFocusChangeListener { }.build()
        start()
        compose.waitUntil(5000) { checkup.sample?.phase == "recording" }
        try {
            check(manager.requestAudioFocus(other) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED)
            idle()
            check(checkup.status.startsWith("试音已中断"))
        } finally {
            manager.abandonAudioFocusRequest(other)
        }
        idle()
        start()
        compose.waitUntil(8000) { checkup.sample?.phase == "playing" }
        icon("关闭检测")
        idle()
        icon("连接与声音")
        check(checkup.report == null && checkup.status.isEmpty())
        icon("关闭检测")
        compose.onNodeWithText("登录").assertExists()
    }
}
