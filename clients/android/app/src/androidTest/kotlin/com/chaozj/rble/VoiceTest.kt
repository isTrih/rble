package com.chaozj.rble

import android.content.Intent
import android.graphics.Bitmap
import android.os.SystemClock
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.UUID
import org.junit.After
import org.junit.Rule
import org.junit.Test

/** Run only with the explicit disposable AVD lab. No production address,
 * hard-coded login or sensitive data in test names, assertions or reports. */
class VoiceTest {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val app get() = instrumentation.targetContext
    private val root get() = app.noBackupFilesDir
    private fun waitFor(step: String, timeout: Long = 15000, predicate: (CallState) -> Boolean) {
        val until = SystemClock.elapsedRealtime() + timeout
        while (!predicate(Calls.current)) {
            if (step == "account" && Calls.current.notice.isNotEmpty()) {
                val code = when {
                    Calls.current.notice.contains("证书") -> "trust"
                    Calls.current.notice.contains("邀请码") -> "invite"
                    Calls.current.notice.contains("密码") -> "password policy"
                    Calls.current.notice.contains("格式") -> "format"
                    else -> "registration"
                }
                error("Failed at " + code)
            }
            if (SystemClock.elapsedRealtime() > until) error("Timed out at $step")
            SystemClock.sleep(50)
        }
    }
    private fun onMain(action: () -> Unit) = instrumentation.runOnMainSync(action)
    private fun click(label: String) = compose.onNodeWithText(label).performClick()
    private fun icon(label: String) = compose.onNodeWithContentDescription(label).assertIsEnabled().performClick()
    private fun screenshot(name: String) {
        compose.waitForIdle()
        val screen = instrumentation.uiAutomation.takeScreenshot() ?: return
        File(root, "qa-$name.png").outputStream().use { screen.compress(Bitmap.CompressFormat.PNG, 100, it) }
        screen.recycle()
    }

    @After fun finish() {
        if (Calls.current.host != "10.0.2.2") return
        onMain {
            Calls.leave()
            if (Calls.current.account != null) Native.command("logout")
        }
        waitFor("sign out") { it.account == null }
        File(root, "qa-invite").delete()
    }

    private fun media() {
        waitFor("media service") { it.media && it.canAvatar && it.chat?.upload == true }
        val picture = File(root, "qa-media-photo")
        val clip = File(root, "qa-media-clip")
        onMain { MediaFiles.select(true, false) { picture.inputStream() } }
        waitFor("avatar") { it.account?.avatar != null && !MediaFiles.busy }
        onMain { MediaFiles.select(false, false) { picture.inputStream() } }
        waitFor("media picture") { MediaFiles.editor.parts.size == 1 }
        onMain { MediaFiles.select(false, true) { clip.inputStream() } }
        waitFor("media video") { MediaFiles.editor.parts.size == 2 }
        icon("发送")
        waitFor("media post") { it.chat?.messages?.lastOrNull()?.files?.size == 2 }
        val post = checkNotNull(Calls.current.chat).messages.last()
        check(post.files.last().video)
        val cache = File(root, "lab/previews")
        waitFor("media preview") { cache.walkTopDown().count { it.isFile && it.extension == "png" } >= 3 }
        screenshot("attachments")
        onMain { MediaFiles.open(post.files.last()) }
        waitFor("open attachment") { MediaFiles.link?.endsWith("/primary") == true }
        click("取消")
        onMain { Calls.chat(checkNotNull(Calls.current.chat), obj("kind" to "withdraw", "id" to post.id)) }
        waitFor("withdraw") { it.chat?.messages?.lastOrNull()?.text == null }
        onMain { MediaFiles.clearAvatar() }
        waitFor("reset avatar") { it.account?.avatar == null && !MediaFiles.busy }
        File(root, "qa-media-result").writeText("PASS")
    }

    @Test fun voiceMessagingAndBackground() {
        check(BuildConfig.DEBUG && File(root, "loopback.pem").isFile && File(root, "qa-invite").isFile)
        waitFor("local trust") { it.ready && it.host == "10.0.2.2" && !it.busy }
        val vault = Vault(root)
        val proof = ByteArray(32).also { java.security.SecureRandom().nextBytes(it) }
        vault.write("vault.invalid", proof)
        check(vault.read("vault.invalid").contentEquals(proof))
        check(vault.read("other.invalid").isEmpty())
        vault.write("vault.invalid", ByteArray(0))
        check(vault.read("vault.invalid").isEmpty())
        val seed = File(root, "qa-invite").readText().trim()
        val name = "mobile" + UUID.randomUUID().toString().take(8)
        click("使用邀请码注册")
        val fields = compose.onAllNodes(hasSetTextAction())
        fields.assertCountEquals(3)
        fields[0].performTextInput(name)
        fields[1].performTextInput(seed)
        fields[2].performTextInput(UUID.randomUUID().toString())
        compose.onNodeWithText("注册并登录").assertIsEnabled().performScrollTo().performClick()
        waitFor("account") { it.account?.name == name && it.live }
        click("连接语音")
        waitFor("secure voice") { it.phase == "connected" && it.room?.udp == true && it.chat?.send == true }
        val session = checkNotNull(Calls.current.room).session
        check(!Calls.current.audio.deaf && Calls.current.audio.muted)
        screenshot("channel")
        icon("打开麦克风")
        waitFor("mic on") { !it.audio.muted }
        SystemClock.sleep(1200)
        onMain { Native.command("diagnostics") }
        waitFor("quality") { it.diagnostics.isNotEmpty() }
        check(!Calls.current.inputFailed && Calls.current.inputCallbacks > 0) { "No microphone callbacks" }
        check(!Calls.current.outputFailed && Calls.current.outputCallbacks > 0) { "No speaker callbacks" }
        icon("关闭麦克风")
        icon("关闭扬声器")
        waitFor("private") { it.audio.muted && it.audio.deaf }
        val other = checkNotNull(Calls.current.room).lanes.first { it.id != null && it.id != Calls.current.room?.channel && it.canEnter }
        compose.onNodeWithText(other.name).performScrollTo().performClick()
        waitFor("move") { it.room?.channel == other.id && it.chat?.channel == other.id }
        check(Calls.current.audio.muted && Calls.current.audio.deaf)
        check(Calls.current.room?.session == session)
        val joined = Calls.current.joinedAt
        click("消息")
        val body = "Hello **Rble**"
        compose.onNode(hasSetTextAction()).performTextInput(body)
        icon("发送")
        waitFor("send") { it.chat?.messages?.any { message -> message.text == body && message.author == it.account?.id } == true }
        val original = checkNotNull(Calls.current.receipt).first
        compose.onAllNodesWithContentDescription("消息操作").onFirst().performClick()
        click("引用")
        compose.onNode(hasText("引用 ", substring = true)).assertIsDisplayed()
        compose.onNode(hasSetTextAction()).performTextInput("收到")
        compose.onNode(hasSetTextAction()).assertTextContains("收到")
        screenshot("reply")
        icon("发送")
        waitFor("reply receipt") { it.receipt != null && it.receipt.first != original }
        check(Calls.current.receipt?.second == true) { "Reply was rejected" }
        waitFor("quote") { it.chat?.messages?.any { message -> message.text == "收到" && message.author == it.account?.id && message.quote != null } == true }
        screenshot("chat")
        if (InstrumentationRegistry.getArguments().getString("media") == "true") media()
        val microphoneTest = InstrumentationRegistry.getArguments().getString("microphone") == "true"
        onMain {
            Calls.audio(if (microphoneTest) Calls.current.audio.copy(muted = false, deaf = false)
                else Calls.current.audio.copy(ptt = true))
        }
        val before = Calls.current
        instrumentation.uiAutomation.executeShellCommand("input keyevent KEYCODE_HOME").close()
        SystemClock.sleep(35000)
        check(Calls.current.room?.session == session && Calls.current.joinedAt == joined)
        check(Calls.current.phase == "connected" && Calls.current.room?.udp == true)
        check(Calls.current.audio == before.audio)
        if (microphoneTest) {
            onMain { Native.command("diagnostics") }
            waitFor("background audio") {
                it.inputCallbacks > before.inputCallbacks + 100 && it.outputCallbacks > before.outputCallbacks + 100
            }
        }
        app.startActivity(Intent(app, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP))
        waitFor("return to app") { it.phase == "connected" && it.room?.channel == other.id }
        if (!microphoneTest) {
            icon("打开扬声器")
            icon("打开麦克风")
        }
        waitFor("resume mic") { !it.audio.deaf && !it.audio.muted }
        if (!microphoneTest) compose.onNodeWithText("按住说话").performTouchInput { down(center); advanceEventTime(120); up() }
        icon("离开语音")
        waitFor("hang up") { it.room == null && !it.inCall && Calls.service == null }
    }
}
