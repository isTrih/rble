package com.chaozj.rble

import android.content.ContentValues
import android.content.Intent
import android.content.pm.ServiceInfo
import android.provider.MediaStore
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.graphics.Bitmap
import android.os.SystemClock
import android.view.WindowManager
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.UUID
import kotlinx.coroutines.*
import org.json.JSONObject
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
            if (step in listOf("selected", "forum", "mention list", "member candidates", "private chat",
                    "remember reading", "cleared position")) compose.mainClock.advanceTimeBy(75)
            SystemClock.sleep(50)
        }
    }
    private fun onMain(action: () -> Unit) = instrumentation.runOnMainSync(action)
    private fun checkForeground(microphone: Boolean) {
        val expected = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK or
            (if (Build.VERSION.SDK_INT >= 30 && microphone) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0)
        onMain { check(Calls.service?.foregroundServiceType == expected) }
    }
    private fun click(label: String) = compose.onNodeWithText(label).performClick()
    private fun icon(label: String) = compose.onNodeWithContentDescription(label).assertIsEnabled().performClick()
    // WindowInsets animations live on the system clock outside Compose.
    // Wait until the keyboard has stopped moving before tapping the toolbar.
    private fun settleKeyboard() {
        val decor = compose.activity.window.decorView
        var stableSince = SystemClock.elapsedRealtime()
        var last = -1
        compose.waitUntil(5000) {
            var inset = 0
            onMain { inset = ViewCompat.getRootWindowInsets(decor)?.getInsets(WindowInsetsCompat.Type.ime())?.bottom ?: 0 }
            if (inset != last) {
                last = inset
                stableSince = SystemClock.elapsedRealtime()
            }
            SystemClock.elapsedRealtime() - stableSince > 350
        }
        compose.waitForIdle()
    }

    private fun screenshot(name: String) {
        compose.waitForIdle()
        SystemClock.sleep(180)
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
        File(root, "qa-owner").delete()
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
        if (InstrumentationRegistry.getArguments().getString("imageSizes") == "true") {
            check(post.imageSizes == mapOf(checkNotNull(post.files.first().id) to PhotoSize(800, 450)))
        }
        val cache = File(root, "lab/previews")
        waitFor("media preview") { cache.walkTopDown().count { it.isFile && it.extension == "png" } >= 3 }
        screenshot("attachments")
        onMain { MediaFiles.open(post.files.last()) }
        waitFor("open attachment") { MediaFiles.video && MediaFiles.localPath?.let { File(it).isFile } == true }
        check(MediaFiles.link == null)
        val encoded = File(requireNotNull(MediaFiles.localPath))
        checkCompressedSample(encoded, clip)
        File(root, "qa-media-size").writeText("${clip.length()} ${encoded.length()}")
        compose.waitUntilExactlyOneExists(hasContentDescription("关闭预览"), 3000)
        icon("关闭预览")
        waitFor("video closed") { MediaFiles.opening == null }
        onMain { MediaFiles.open(post.files.last()) }
        waitFor("cached movie") { MediaFiles.video && MediaFiles.localPath?.let { File(it).isFile } == true }
        val live = File(requireNotNull(MediaFiles.localPath))
        onMain { MediaFiles.mediaCache() }
        waitFor("media usage") { !MediaFiles.checkingCache && (MediaFiles.cacheBytes ?: 0L) >= live.length() }
        onMain { MediaFiles.mediaCache(true) }
        waitFor("cache cleared") { !MediaFiles.checkingCache && MediaFiles.cacheBytes == 0L }
        check(live.isFile)
        icon("关闭预览")
        waitFor("cached movie closed") { MediaFiles.opening == null }
        onMain { MediaFiles.open(post.files.first()) }
        waitFor("open picture") { !MediaFiles.video && MediaFiles.localPath?.let { File(it).isFile } == true }
        compose.waitUntilExactlyOneExists(hasContentDescription("图片预览"), 5000)
        compose.onNodeWithContentDescription("图片预览").performTouchInput { doubleClick() }
        val place = Calls.current.places.orEmpty().first { it.canForward && it.id != Calls.current.chat?.channel }
        icon("转发")
        compose.waitUntilExactlyOneExists(hasTestTag("forward-${place.id}"), 4000)
        compose.onNodeWithTag("forward-${place.id}").performClick()
        waitFor("forward attachment") { MediaFiles.opening == null && it.chat?.channel == 0L }
        check(Calls.current.inCall)
        onMain { Calls.chat(checkNotNull(Calls.current.chat), obj("kind" to "withdraw", "id" to post.id)) }
        waitFor("withdraw") { it.chat?.messages?.lastOrNull()?.text == null }
        onMain { MediaFiles.clearAvatar() }
        waitFor("reset avatar") { it.account?.avatar == null && !MediaFiles.busy }
        File(root, "qa-media-result").writeText("PASS")
    }

    private fun manage(request: JSONObject): JSONObject = runBlocking {
        checkNotNull(withContext(Dispatchers.Main) { AdminRequests.send(request) })
    }

    // Storage Access Framework returns content: URIs. Use private, pending
    // provider entries in the disposable AVD and never publish them to Downloads.
    private fun fileManager() {
        check(Calls.current.host == "10.0.2.2" && Calls.current.media)
        val key = checkNotNull(Calls.current.chat).destination.instance
        compose.onNodeWithTag("channel-files").performClick()
        waitFor("file directory") { ChannelFiles.page?.current?.key == key }
        check(ChannelFiles.page?.current?.upload == true)
        icon("所有频道")
        waitFor("server folders") { ChannelFiles.page?.folders?.any { folder -> folder.key == key } == true }
        screenshot("folders")
        click("训练室")
        waitFor("back to folder") { ChannelFiles.page?.current?.key == key }
        val resolver = app.contentResolver
        val content = ByteArray((1 shl 20) + 71) { it.toByte() }
        fun pending(label: String) = checkNotNull(resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI,
            ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, "$label.rble-data")
                put(MediaStore.MediaColumns.MIME_TYPE, "application/octet-stream")
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }))
        val source = pending("联赛数据")
        try {
            checkNotNull(resolver.openOutputStream(source)).use { it.write(content) }
            onMain { ChannelFiles.upload(source, key) }
            waitFor("upload file") { !ChannelFiles.busy && ChannelFiles.page?.files?.size == 1 }
            val item = checkNotNull(ChannelFiles.page).files.single()
            check(item.bytes == content.size.toLong() && item.remove)
            screenshot("files")
            icon("关闭文件")
            compose.waitUntilDoesNotExist(hasTestTag("file-browser"), 3000)
            onMain { ChannelFiles.select(item) }
            waitFor("download file") { ChannelFiles.saveRequest != null }
            val destination = pending("校验副本")
            try {
                onMain { ChannelFiles.save(destination, checkNotNull(ChannelFiles.saveRequest)) }
                waitFor("save file") { !ChannelFiles.busy }
                check(checkNotNull(resolver.openInputStream(destination)).use { it.readBytes() }.contentEquals(content))
            } finally { resolver.delete(destination, null, null) }
            compose.onNodeWithTag("channel-files").performClick()
            waitFor("open saved folder") { ChannelFiles.page?.files?.singleOrNull()?.id == item.id }
            compose.waitUntilExactlyOneExists(hasContentDescription("移除文件"), 4000)
            icon("移除文件")
            compose.waitUntilExactlyOneExists(hasText("移除"), 5000)
            click("移除")
            waitFor("remove file") { !ChannelFiles.busy && ChannelFiles.page?.files?.isEmpty() == true }
            icon("关闭文件")
        } finally { resolver.delete(source, null, null) }
    }

    private fun configureClients() {
        fun tap(label: String) {
            compose.waitUntilExactlyOneExists(hasText(label), 5000)
            compose.onNodeWithText(label).performScrollTo().assertIsEnabled().performClick()
        }
        if (manage(obj("kind" to "status")).optLong("schema") >= 16) {
            tap("版本分发")
            compose.waitUntilExactlyOneExists(hasText("本社区还没有通知过这个通道。"), 5000)
            compose.onNodeWithText("核验并预览").assertIsEnabled()
            icon("返回")
        }
        val before = manage(obj("kind" to "client_config"))
        check(before.getJSONArray("rules").length() == 0)
        val version = before.getLong("revision")
        tap("客户端云控")
        tap("添加规则")
        icon("返回")
        tap("添加规则")
        compose.onNodeWithText("规则标识，如 weekend").performTextInput("android-preview")
        compose.onNodeWithText("欢迎语").performScrollTo().performTextInput("联赛集合")
        settleKeyboard()
        tap("存入草稿")
        icon("返回")
        compose.waitUntilExactlyOneExists(hasText("放弃未发布的草稿？"), 4000)
        click("取消")
        tap("在本机预览")
        compose.waitUntilExactlyOneExists(hasText("命中规则"), 5000)
        compose.onNodeWithText("联赛集合").assertExists()
        check(Calls.current.theme.welcome.isEmpty())
        tap("发布配置")
        click("确认")
        waitFor("config publish") { it.theme.welcome == "联赛集合" }
        tap("恢复内置默认")
        click("确认")
        waitFor("config rollback") { it.theme.welcome.isEmpty() }
        compose.waitUntilExactlyOneExists(hasText("当前版本 " + (version + 2)), 5000)
        icon("返回")
    }

    private fun extensionCheck(file: File) {
        check(Calls.current.host == "10.0.2.2" && file.isFile)
        val session = checkNotNull(Calls.current.room).session
        val events = org.json.JSONArray(listOf("account.registered"))
        val body = obj("name" to "Android QA", "valid_days" to 1, "scope" to obj("events" to events))
        val created = manage(obj("kind" to "create_bot", "body" to body))
        check(created.remove("token") is String)
        val id = created.rowId
        val list = manage(obj("kind" to "extensions", "plugins" to false))
        check(list.entries("items").any { it.rowId == id && !it.has("token") })
        check(manage(obj("kind" to "rotate_bot", "id" to id, "revision" to 1, "valid_days" to 3)).remove("token") is String)
        manage(obj("kind" to "revoke_bot", "id" to id))
        val bytes = file.readBytes()
        check(file.delete())
        val hash = java.security.MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }
        val scope = obj("events" to events, "capabilities" to org.json.JSONArray(listOf("profile","key_value")))
        val manifest = obj("abi" to 1, "scope" to scope, "version" to "1.0.0", "sha256" to hash)
        val module = obj("name" to "Android guest", "revision" to 0, "manifest" to manifest,
            "module" to android.util.Base64.encodeToString(bytes, android.util.Base64.NO_WRAP))
        val guest = manage(obj("kind" to "save_plugin", "body" to module)).rowId
        check(manage(obj("kind" to "extensions", "plugins" to true)).entries("items").any { it.rowId == guest })
        for ((index, op) in listOf("reload","disable","enable","uninstall").withIndex()) {
            manage(obj("kind" to "plugin", "id" to guest, "action" to op, "revision" to index+1))
        }
        check(Calls.current.room?.session == session && Calls.current.room?.udp == true)
    }

    private fun ornaments() {
        waitFor("worn art") { it.media && it.account?.worn?.titles?.firstOrNull()?.label == "领航员" }
        var imported: JSONObject? = null
        onMain {
            MediaFiles.select(false, false, cosmetic = { imported = it }) {
                File(root,"qa-media-photo").inputStream()
            }
        }
        waitFor("admin upload") { !MediaFiles.busy }
        val item = checkNotNull(imported)
        val asset = item.getJSONObject("asset")
        check(asset.getInt("width") == 800 && asset.getInt("height") == 450)
        check(asset.text("static_key").startsWith("media/") && asset.text("static_format") == "webp")
        check(File(item.getString("preview")).isFile && MediaFiles.editor.parts.isEmpty())
        val worn = checkNotNull(Calls.current.account?.worn)
        check(worn.badges.single().label == "星火")
        val refs = listOfNotNull(worn.avatar, worn.frame, worn.titles.single().key, worn.badges.single().key,
            worn.bubble, worn.profile, worn.background)
        check(refs.size == 7)
        runBlocking {
            withContext(Dispatchers.Main) {
                for (ref in refs) {
                    val art = checkNotNull(MediaFiles.decoration(ref))
                    check(art.base.motion == null && ArtBitmaps.get(art.base.path)?.width == 96)
                    if (ref == worn.bubble) {
                        check(art.insets == listOf(9,9,9,9) && art.padding == listOf(8,20,8,12) && art.corner != null)
                    }
                    if (ref == worn.frame) check(art.layers.size == 1)
                    if (ref == worn.avatar || ref == worn.badges.single().key) continue
                    check(art.canAnimate)
                    val moving = checkNotNull(MediaFiles.decoration(ref.copy(motion = true)))
                    check(moving.base.path == art.base.path)
                    val sheet = checkNotNull(moving.base.motion)
                    check(sheet.delays.size == 2 && ArtBitmaps.get(sheet.path)?.width == sheet.width * sheet.columns)
                }
            }
        }
    }

    private fun management(user: Long) {
        check(Calls.current.host == "10.0.2.2" && File(root, "loopback.pem").isFile)
        // PiP transitions and temporary notices can overlap the inbox toolbar.
        // Use the accessible action, then wait for the new popup or dialog.
        fun inboxAction(description: String, expected: String) {
            compose.waitUntilExactlyOneExists(hasContentDescription(description), 5000)
            compose.onNodeWithContentDescription(description).assertIsEnabled()
                .performSemanticsAction(SemanticsActions.OnClick)
            compose.waitUntilExactlyOneExists(hasText(expected), 5000)
        }
        fun openMenu() = inboxAction("主菜单", "刷新会话")
        fun profile() {
            compose.onNode(hasText("我的") and hasClickAction()).performClick()
            compose.waitUntilExactlyOneExists(hasContentDescription("返回会话"), 5000)
            compose.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("我的装扮"))
        }
        icon("返回")
        openMenu()
        compose.onNodeWithText("管理中心").assertDoesNotExist()
        profile()
        compose.onNodeWithText("管理中心").assertDoesNotExist()
        onMain { Native.command("logout") }
        waitFor("logout") { it.ready && !it.busy && it.account == null }
        val file = File(root, "qa-owner")
        val pass = file.readText().trim()
        check(file.delete())
        onMain { Native.command("login", "host" to "10.0.2.2", "username" to "local_test_owner",
            "password" to pass, "remember" to false) }
        waitFor("owner") { it.account?.has(19) == true && it.live && it.places != null }
        if (InstrumentationRegistry.getArguments().getString("ornaments") == "true") ornaments()
        openMenu()
        click("管理中心")
        compose.waitUntilExactlyOneExists(hasText("成员管理"), 5000)
        compose.onNodeWithText("成员管理").assertIsDisplayed()
        icon("返回")
        openMenu()
        profile()
        compose.onNodeWithText("管理中心").performScrollTo().performClick()
        compose.onNodeWithText("成员管理").performScrollTo().performClick()
        compose.waitUntil(10_000) { compose.onAllNodesWithText("成员管理").fetchSemanticsNodes().isNotEmpty() }
        icon("返回")
        compose.onNodeWithText("运行状态").performScrollTo().performClick()
        compose.waitUntilExactlyOneExists(hasText("通话成员"), 5000)
        icon("返回")
        val schema = manage(obj("kind" to "status")).optInt("schema")
        if (schema >= 18) {
            val actor = checkNotNull(Calls.current.account)
            fun defaults() = manage(obj("kind" to "list", "resource" to "roles"))
                .entries("roles").first { it.rowId == 1L }
            val member = defaults()
            check(member.optLong("permissions") == 3841L && member.optBoolean("can_edit_permissions"))
            check(actor.canEditRolePermissions(1, true, true) && !actor.canEditRolePermissions(2, true, true))
            val delegate = actor.copy(roles = listOf(1, 3))
            check(!delegate.canEditRolePermissions(1, true, true) && !delegate.canOverride("role", 1))
            compose.onNodeWithText("角色与权限").performScrollTo().performClick()
            compose.waitUntilExactlyOneExists(hasText("默认成员"), 8_000)
            compose.onNodeWithText("Owner").performScrollTo().performClick()
            compose.onNodeWithText("保存角色").assertDoesNotExist()
            icon("返回")
            for (mask in listOf(1793L, 3841L)) {
                compose.waitUntilExactlyOneExists(hasText("默认成员"), 8_000)
                compose.onNodeWithText("默认成员").performScrollTo().performClick()
                compose.onNodeWithText("保存默认权限").assertIsNotEnabled()
                compose.onNodeWithText("上传媒体").performScrollTo().performClick()
                compose.onNodeWithText("保存默认权限").assertIsEnabled().performScrollTo().performClick()
                click("取消")
                click("保存默认权限")
                click("确认")
                compose.waitUntilExactlyOneExists(hasText("创建角色"), 8_000)
                check(defaults().optLong("permissions") == mask)
            }
            icon("返回")
        }
        if (schema >= 14) configureClients()
        if (schema >= 15) {
            for ((tab, action) in listOf("插件" to "安装插件", "机器人" to "新建机器人")) {
                compose.onNodeWithText(tab).performScrollTo().performClick()
                compose.waitUntilExactlyOneExists(hasText(action), 8000)
                click(action)
                compose.onNodeWithText("名称").assertExists()
                icon("返回")
                compose.waitUntilExactlyOneExists(hasText(action), 8000)
                icon("返回")
            }
        }
        compose.onNodeWithText("邀请码").performScrollTo().performClick()
        click("新建邀请")
        click("生成邀请码")
        compose.waitUntil(10_000) { compose.onAllNodesWithText("复制").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithText("显示").assertExists()
        val probe = CallState()
        val invalid = decodeUpdate(obj("type" to "failure", "message" to "bad_reset"))!!(probe)
        check(invalid.resetRevision == probe.resetRevision)
        val recovered = decodeUpdate(obj("type" to "password_reset", "message" to "ok"))!!(invalid)
        check(recovered.resetRevision == probe.resetRevision + 1 && recovered.noticeOnPage)
        click("完成")
        icon("返回")
        icon("返回")
        fun list(name: String, key: String = name, member: Long? = null) =
            manage(obj("kind" to "list", "resource" to name, "user" to member)).entries(key)
        val invite = list("invites").first()
        manage(obj("kind" to "revoke_invite", "id" to invite.rowId))
        check(list("invites").any { it.rowId == invite.rowId && it.optBoolean("revoked") })
        val role = manage(obj("kind" to "role", "body" to obj("name" to "话题维护", "priority" to 25, "permissions" to "1024")))
        manage(obj("kind" to "assign", "user" to user, "role" to role.rowId, "grant" to true))
        manage(obj("kind" to "level", "id" to user, "body" to obj("level" to 4, "xp" to 500)))
        val member = list("users").first { it.rowId == user }
        check(member.optInt("level") == 4 && role.rowId in member.ids("roles"))
        val policy = obj("scope" to "channel", "resource" to 0, "subject" to "role", "subject_id" to role.rowId,
            "allow" to "0", "deny" to "512")
        manage(obj("kind" to "override", "body" to policy))
        check(list("overrides").any { it.optLong("subject_id") == role.rowId && it.optLong("deny") == 512L })
        manage(obj("kind" to "override", "body" to policy.put("deny", "0")))
        val image = obj("static_key" to "tests/rally.webp", "static_format" to "webp", "width" to 64, "height" to 64)
        val badge = manage(obj("kind" to "cosmetic", "body" to obj("kind" to "badge", "name" to "训练", "asset" to image)))
        val grant = manage(obj("kind" to "grant", "user" to user, "cosmetic_id" to badge.rowId))
        check(list("grants", member = user).any { it.rowId == grant.rowId })
        manage(obj("kind" to "revoke_grant", "id" to grant.rowId))
        check(list("grants", member = user).none { it.rowId == grant.rowId })
        for (action in listOf("disable", "enable", "signout", "reset")) {
            val result = manage(obj("kind" to "account", "id" to user, "action" to action))
            if (action == "reset") check(result.has("resetCode"))
            check(list("users").first { it.rowId == user }.optBoolean("disabled") == (action == "disable"))
        }
        check(list("audit").isNotEmpty())
        check(list("media", "items").isNotEmpty())
        icon("返回会话")
        compose.onNodeWithTag("channel-directory").assertIsDisplayed()
        if (Calls.current.media) {
            onMain { Calls.join(0L) }
            waitFor("file call") { it.room?.udp == true }
            val module = File(root,"qa-media-wasm")
            if (module.isFile) extensionCheck(module)
        }
        onMain { Native.command("create_forum", "name" to "训练室") }
        waitFor("new forum") { s -> s.places.orEmpty().any { it.forum && it.name == "训练室" } }
        val forum = Calls.current.places.orEmpty().first { it.forum && it.name == "训练室" }
        check(!forum.join && forum.browse)
        compose.waitForIdle()
        compose.onNodeWithTag("channel-directory").performScrollToNode(hasText(forum.name))
        compose.onNodeWithText(forum.name).performTouchInput { click() }
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
        waitFor("forum") { it.chat?.createTopic == true && !it.chat.send }
        if (Calls.current.media) {
            val call = checkNotNull(Calls.current.room).session
            fileManager()
            check(Calls.current.room?.session == call && Calls.current.room?.udp == true)
            onMain { Calls.leave() }
            waitFor("file call end") { !it.inCall }
        }
        click("发布帖子")
        val fields = compose.onAllNodes(hasSetTextAction())
        fields[0].performTextInput("周六训练")
        fields[1].performTextInput("联赛 集合")
        fields[2].performTextInput("晚上见")
        compose.onNodeWithText("发布").performScrollTo().performClick()
        waitFor("forum post") { it.chat?.topics?.firstOrNull()?.title == "周六训练" }
        click("周六训练")
        waitFor("open post") { it.chat?.topic != null && it.chat.send }
        val beforeReply = Calls.current.receipt
        compose.onNode(hasSetTextAction()).performTextInput("准时到")
        settleKeyboard()
        compose.onNode(hasSetTextAction()).assertTextContains("准时到")
        screenshot("forum-reply")
        icon("发送")
        waitFor("reply acknowledged") { it.receipt != beforeReply }
        check(Calls.current.receipt?.second == true)
        waitFor("forum reply") { it.chat?.topic?.replies == 1 }
        check(Calls.current.chat?.moderate == true)
        check(Calls.current.chat?.messages?.map { it.floor } == listOf(1, 2))
        check(ChannelFiles.receipt.isEmpty())
        for (notice in listOf("频道变更已生效。", "文件已保存。", "文件已移除。", "文件已下载，打开服务器文件选择保存位置。")) {
            check(Calls.current.notice != notice)
            compose.onNodeWithText(notice).assertDoesNotExist()
        }
        screenshot("thread")
        settleKeyboard()
        compose.waitUntil(6000) { Calls.current.notice.isEmpty() }
        compose.mainClock.advanceTimeBy(500)
        icon("管理讨论")
        compose.waitUntilExactlyOneExists(hasText("锁定"), 3000)
        click("锁定")
        waitFor("lock") { it.chat?.topic?.locked == true && !it.chat.send }
        icon("管理讨论")
        compose.waitUntilExactlyOneExists(hasText("归档"), 3000)
        click("归档")
        waitFor("archive") { it.chat?.topic?.archived == true }
        val id = checkNotNull(Calls.current.chat?.topic?.id)
        onMain { Calls.chat(checkNotNull(Calls.current.chat), obj("kind" to "withdraw", "id" to id)) }
        waitFor("removed topic") { it.chat?.forum == true && it.chat.topics.isEmpty() && it.selection?.topic == null }
        check(!Calls.current.inCall)
        icon("返回")
        inboxAction("发起私聊", "成员昵称或编号")
        // The unfiltered list is capped. Look up the intended test member.
        compose.onNode(hasSetTextAction() and hasAnyAncestor(isDialog())).performTextInput(user.toString())
        waitFor("member candidates") { Recipients.items.firstOrNull()?.member == user && !Recipients.fetching }
        settleKeyboard()
        val person = Recipients.items.first { it.member == user }
        compose.waitUntilExactlyOneExists(hasText(person.caption), 5000)
        click(person.caption)
        waitFor("private chat") { it.selected?.direct == true && it.chat?.send == true }
        val previousReceipt = Calls.current.receipt
        compose.onNodeWithTag("composer").performTextInput("你好")
        settleKeyboard()
        compose.onNodeWithTag("composer").assertTextContains("你好")
        icon("发送")
        waitFor("private receipt") { it.receipt != previousReceipt }
        check(Calls.current.receipt?.second == true)
        waitFor("private message") { it.chat?.messages?.lastOrNull()?.text == "你好" }
        check(!Calls.current.inCall)
    }

    private fun messageNavigation() {
        val page = checkNotNull(Calls.current.chat)
        val reply = page.messages.last { it.author == Calls.current.account?.id && it.text == "收到" }
        val source = checkNotNull(reply.quoteId)
        val composer = compose.onNodeWithTag("composer")
        val history = compose.onNodeWithTag("history")
        val latest = hasContentDescription("跳到最新消息")
        fun send(text: String) {
            composer.performTextInput(text)
            icon("发送")
            compose.waitUntil(8000) {
                Calls.current.chat?.messages?.lastOrNull()?.text == text && Calls.current.messagePosition == null
            }
            compose.waitUntilDoesNotExist(latest, 4000)
        }
        fun scrollTo(id: Long) {
            history.performScrollToIndex(checkNotNull(Calls.current.chat?.displayIndex(id)))
            compose.waitUntilExactlyOneExists(latest, 4000)
        }
        send("集合说明 https://rble.example/guide 和 tg://resolve?domain=rble")
        check(Calls.current.chat?.messages?.last()?.runs?.map { it.url }?.filter { it.isNotEmpty() } ==
            listOf("https://rble.example/guide", "tg://resolve?domain=rble"))
        screenshot("links")
        send((1..40).joinToString("\n") { "翻阅历史 · 第 $it 行" })
        val longPost = checkNotNull(Calls.current.chat).messages.last().id
        scrollTo(reply.id)
        compose.onNodeWithText("┃ " + reply.quote).performClick()
        compose.waitUntilExactlyOneExists(hasContentDescription("返回引用处"), 4000)
        compose.onNodeWithTag("post-$source").assertIsDisplayed()
        screenshot("located")
        icon("返回引用处")
        compose.waitUntilDoesNotExist(hasContentDescription("返回引用处"), 4000)
        compose.onNodeWithTag("post-${reply.id}").assertIsDisplayed()
        icon("跳到最新消息")
        compose.waitUntilDoesNotExist(latest, 4000)
        scrollTo(source)
        compose.onNodeWithTag("post-$source").performTouchInput { swipeLeft() }
        compose.waitUntil(4000) { MediaFiles.editor.reply.value?.id == source }
        composer.assertIsFocused()
        send("从历史回到最新")
        check(Calls.current.chat?.messages?.lastOrNull()?.quoteId == source)
        compose.onNodeWithText("从历史回到最新").assertIsDisplayed()
        scrollTo(reply.id)
        compose.onNodeWithTag("post-${reply.id}").performTouchInput { swipeLeft() }
        compose.waitUntil(4000) { MediaFiles.editor.reply.value?.id == reply.id }
        send("二层引用")
        val nested = checkNotNull(Calls.current.chat?.messages?.lastOrNull())
        check(nested.quoteId == reply.id)
        compose.onNodeWithText("┃ " + nested.quote).performClick()
        compose.waitUntilExactlyOneExists(hasContentDescription("返回引用处"), 4000)
        compose.onNodeWithTag("post-${reply.id}").assertIsDisplayed()
        compose.onNodeWithText("┃ " + reply.quote).performClick()
        compose.waitForIdle()
        compose.waitUntil(4000) { Calls.current.messagePosition == null }
        compose.onNodeWithTag("post-$source").assertIsDisplayed()
        icon("返回引用处")
        compose.onNodeWithTag("post-${reply.id}").assertIsDisplayed()
        icon("返回引用处")
        compose.waitUntilDoesNotExist(hasContentDescription("返回引用处"), 4000)
        compose.onNodeWithTag("post-${nested.id}").assertIsDisplayed()
        composer.performTextInput("查找时保留")
        icon("查找已加载的消息")
        val find = compose.onNodeWithTag("find-message")
        find.performTextInput("hELLo rBLe")
        compose.waitUntil(6000) { Calls.current.match?.selected == source }
        settleKeyboard()
        compose.onNodeWithTag("post-$source").assertIsDisplayed()
        screenshot("find")
        find.performTextReplacement("历史")
        val lastMatch = checkNotNull(Calls.current.chat?.messages?.last { it.text == "从历史回到最新" }?.id)
        compose.waitUntil(4000) { Calls.current.match?.selected == lastMatch }
        icon("上一条匹配消息")
        compose.waitUntil(4000) { Calls.current.match?.index == 2 }
        icon("下一条匹配消息")
        compose.waitUntil(4000) { Calls.current.match?.selected == lastMatch }
        find.performTextReplacement("不存在" + UUID.randomUUID())
        compose.waitUntilExactlyOneExists(hasText("无结果"), 4000)
        icon("关闭查找")
        settleKeyboard()
        // A reverse list clamps at its oldest edge. The first short message can
        // be visible without becoming the anchor on a tall or empty test phone.
        scrollTo(longPost)
        waitFor("remember reading") { it.reading?.id == longPost }
        val position = checkNotNull(Calls.current.reading)
        val session = checkNotNull(Calls.current.room).session
        val other = Calls.current.places.orEmpty().first { it.id == Calls.current.room?.channel && it.browse }
        onMain { check(Calls.browse(other.destination)) }
        waitFor("temporary channel") { it.chat?.destination == other.destination }
        compose.waitForIdle()
        check(Calls.current.reading == null && MediaFiles.editor.text.value.isEmpty())
        check(MediaFiles.hasDraft(page.destination) && !MediaFiles.hasDraft(page.destination.copy(topic = source)))
        check(!MediaFiles.hasDraft(checkNotNull(other.destination)))
        onMain { check(Calls.browse(page.destination)) }
        waitFor("restored position") { it.chat?.destination == page.destination && it.reading == position }
        compose.waitUntilExactlyOneExists(latest, 4000)
        compose.onNodeWithTag("post-$longPost").assertIsDisplayed()
        check(Calls.current.room?.session == session)
        icon("跳到最新消息")
        waitFor("cleared position") { it.reading == null }
        compose.waitUntilDoesNotExist(latest, 4000)
        composer.assertTextContains("查找时保留").performTextClearance()
        compose.waitUntil(4000) { !MediaFiles.hasDraft(page.destination) }
        check(Calls.current.chat?.destination == page.destination)
    }

    @Test fun voiceMessagingAndBackground() {
        check(BuildConfig.DEBUG && File(root, "loopback.pem").isFile && File(root, "qa-invite").isFile)
        waitFor("local trust") { it.ready && it.host == "10.0.2.2" && !it.busy }
        val screen = compose.activity
        onMain {
            fun secure() = screen.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0
            check(!screen.hideInSwitcher && !secure())
            try {
                screen.setPreviewHidden(true)
                check(screen.hideInSwitcher && secure() == (Build.VERSION.SDK_INT < 33))
            } finally { screen.setPreviewHidden(false) }
            check(!secure())
        }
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
        // Leave a live local recording and sign in without restarting the
        // process. The registration form survives, the microphone does not.
        if (InstrumentationRegistry.getArguments().getString("media") != "true") {
            compose.onNodeWithContentDescription("连接与声音").performScrollTo().performClick()
            compose.onNodeWithText("录 3 秒并回放").performClick()
            compose.waitUntil(5000) { DeviceCheck.sample?.phase == "recording" }
            icon("关闭检测")
            fields[0].assertTextContains(name)
            check(DeviceCheck.mode == DeviceCheck.Mode.Idle && DeviceCheck.sample == null)
        }
        fields[1].performTextInput(seed)
        fields[2].performTextInput(UUID.randomUUID().toString())
        compose.onNodeWithText("注册并登录").assertIsEnabled().performScrollTo().performClick()
        waitFor("account") { it.account?.name == name && it.live }
        val account = checkNotNull(Calls.current.account)
        check(!account.manages && !account.has(18))
        onMain {
            DeviceCheck.record()
            DeviceCheck.network("10.0.2.2")
            check(DeviceCheck.mode == DeviceCheck.Mode.Idle)
        }
        waitFor("directory") { state -> state.places?.any { it.id == 0L && it.browse } == true }
        val main = Calls.current.places.orEmpty().first { it.id == 0L }
        compose.waitForIdle()
        SystemClock.sleep(300)
        screenshot("home")
        compose.onNodeWithText(main.name).performScrollTo().performTouchInput { click() }
        // combinedClickable defers a single tap until the double-tap window expires.
        compose.mainClock.advanceTimeBy(500)
        compose.waitForIdle()
        waitFor("selected") { it.selection == main.destination }
        waitFor("browse") { it.chat != null }
        check(Calls.current.chat?.send == true && !Calls.current.inCall)
        compose.onNode(hasSetTextAction()).performTextInput("草稿")
        icon("返回")
        icon("连接语音")
        waitFor("secure voice") { it.phase == "connected" && it.room?.udp == true && it.chat?.send == true }
        val session = checkNotNull(Calls.current.room).session
        check(!Calls.current.audio.deaf && Calls.current.audio.muted)
        checkForeground(false)
        val systemAudio = app.getSystemService(AudioManager::class.java)
        val speaker = AudioDeviceInfo.TYPE_BUILTIN_SPEAKER
        val receiver = AudioDeviceInfo.TYPE_BUILTIN_EARPIECE
        fun actual(kind: Int) {
            waitFor("communication output") { state ->
                @Suppress("DEPRECATION")
                val routed = if (Build.VERSION.SDK_INT >= 31) systemAudio.communicationDevice?.type == kind
                    else systemAudio.isSpeakerphoneOn == (kind == speaker) && !systemAudio.isBluetoothScoOn
                state.route.actual?.type == kind && state.route.pending == null && routed
            }
            check(Calls.current.room?.session == session && Calls.current.audio.muted && !Calls.current.audio.deaf)
        }
        actual(speaker)
        if (Calls.current.route.choices.any { it.type == receiver }) {
            compose.onNodeWithTag("call-output").performClick()
            click("听筒")
            actual(receiver)
            compose.onNodeWithTag("call-output").performClick()
            click("扬声器")
            actual(speaker)
        }
        screenshot("channel")
        icon("打开麦克风")
        waitFor("mic on") { !it.audio.muted }
        SystemClock.sleep(1200)
        onMain { Native.command("diagnostics") }
        waitFor("quality") { it.diagnostics.isNotEmpty() }
        check(!Calls.current.inputFailed && Calls.current.inputCallbacks > 0) { "No microphone callbacks" }
        check(!Calls.current.outputFailed && Calls.current.outputCallbacks > 0) { "No speaker callbacks" }
        checkForeground(true)
        icon("关闭麦克风")
        icon("关闭声音")
        waitFor("private") { it.audio.muted && it.audio.deaf }
        val other = Calls.current.places.orEmpty().first { it.id != null && it.id != Calls.current.room?.channel && it.join && it.browse }
        compose.onNodeWithText(other.name).performScrollTo().performTouchInput { doubleClick() }
        waitFor("move") { it.room?.channel == other.id && it.chat?.channel == main.id }
        check(Calls.current.audio.muted && Calls.current.audio.deaf)
        check(Calls.current.room?.session == session)
        check(Calls.current.route.actual?.speaker == true)
        checkForeground(false)
        val joined = Calls.current.joinedAt
        compose.onNodeWithTag("channel-directory").performScrollToNode(hasText(main.name))
        compose.onNodeWithText(main.name).performTouchInput { click() }
        compose.mainClock.advanceTimeBy(500)
        compose.waitUntilExactlyOneExists(hasTestTag("composer"), 3000)
        compose.onNode(hasSetTextAction()).assertTextContains("草稿").performTextClearance()
        val body = "Hello **Rble**"
        val composer = compose.onNodeWithTag("composer")
        composer.performTextInput("Hello Rble")
        settleKeyboard()
        composer.assertTextContains("Hello Rble")
        composer.performTextInputSelection(androidx.compose.ui.text.TextRange(6, 10))
        click("Aa")
        icon("加粗")
        compose.waitForIdle()
        screenshot("format")
        waitFor("selected formatting", 3000) { MediaFiles.editor.text.value == body }
        composer.assertTextContains(body)
        click("Aa")
        icon("发送")
        waitFor("send") { it.chat?.messages?.any { message -> message.text == body && message.author == it.account?.id } == true }
        check(Calls.current.room?.channel == other.id && Calls.current.chat?.channel == main.id)
        val original = checkNotNull(Calls.current.receipt).first
        val ownPost = checkNotNull(Calls.current.chat).messages.last { it.text == body && it.author == account.id }
        compose.onNodeWithTag("message-${ownPost.id}").performTouchInput { longClick() }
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
        messageNavigation()
        check(Calls.current.room?.channel == other.id && Calls.current.room?.session == session)
        if (InstrumentationRegistry.getArguments().getString("media") == "true") {
            click("Aa")
            icon("提及")
            compose.waitForIdle()
            compose.onNodeWithTag("composer").assertTextContains("@")
            waitFor("mention list") { Recipients.items.any { it.member != null } }
            val candidate = Recipients.items.first { it.member != null }
            compose.waitUntilExactlyOneExists(hasText(candidate.caption), 5000)
            click(candidate.caption)
            check(MediaFiles.editor.wire().trim() == candidate.token)
            icon("发送")
            waitFor("mention") { it.chat?.messages?.lastOrNull()?.runs?.firstOrNull()?.mention == candidate.token }
        }
        if (InstrumentationRegistry.getArguments().getString("media") == "true") media()
        val microphoneTest = InstrumentationRegistry.getArguments().getString("microphone") == "true"
        onMain {
            Calls.audio(if (microphoneTest) Calls.current.audio.copy(muted = false, deaf = false)
                else Calls.current.audio.copy(ptt = true))
        }
        val before = Calls.current
        val activity = compose.activity
        instrumentation.uiAutomation.executeShellCommand("input keyevent KEYCODE_HOME").close()
        SystemClock.sleep(2200)
        check(activity.isInPictureInPictureMode) { "PiP missing" }
        compose.mainClock.advanceTimeBy(300)
        onMain {
            check(activity.compact.isShown)
            check(activity.compact.contentDescription.contains(other.name))
            check(activity.compact.contentDescription.contains("加入"))
            check(!activity.compact.contentDescription.contains(body))
        }
        SystemClock.sleep(350)
        screenshot("pip")
        SystemClock.sleep(33000)
        check(Calls.current.room?.session == session && Calls.current.joinedAt == joined)
        check(Calls.current.phase == "connected" && Calls.current.room?.udp == true)
        check(Calls.current.audio == before.audio)
        checkForeground(microphoneTest)
        if (microphoneTest) {
            onMain { Native.command("diagnostics") }
            waitFor("background audio") {
                it.inputCallbacks > before.inputCallbacks + 100 && it.outputCallbacks > before.outputCallbacks + 100
            }
        }
        app.startActivity(Intent(app, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP))
        waitFor("return to app") { it.phase == "connected" && it.room?.channel == other.id && !activity.isInPictureInPictureMode }
        compose.waitUntil(5000) { activity.hasWindowFocus() && !activity.compact.isShown }
        if (!microphoneTest) {
            icon("打开声音")
            icon("打开麦克风")
        }
        waitFor("resume mic") { !it.audio.deaf && !it.audio.muted }
        if (!microphoneTest) compose.onNodeWithText("按住说话").performTouchInput { down(center); advanceEventTime(120); up() }
        icon("离开语音")
        waitFor("hang up") { it.room == null && !it.inCall && Calls.service == null }
        check(Calls.current.chat?.channel == main.id && Calls.current.chat?.send == true)
        if (File(root, "qa-owner").isFile) management(account.id)
    }
}
