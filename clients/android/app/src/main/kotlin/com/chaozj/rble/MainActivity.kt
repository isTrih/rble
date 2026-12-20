package com.chaozj.rble

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.app.PictureInPictureUiState
import android.content.res.Configuration
import android.os.Build
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.ui.platform.ComposeView
import android.view.View
import android.view.WindowManager
import androidx.core.content.edit
import androidx.core.view.isVisible
import android.widget.FrameLayout
import kotlinx.coroutines.launch
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle

class MainActivity : ComponentActivity() {
    internal var hideInSwitcher by mutableStateOf(false)
        private set

    internal fun setPreviewHidden(hidden: Boolean) {
        hideInSwitcher = hidden
        applyPreviewPolicy()
        getPreferences(MODE_PRIVATE).edit { putBoolean("hideInSwitcher", hidden) }
    }

    private fun applyPreviewPolicy() {
        if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(!hideInSwitcher)
        else if (hideInSwitcher) window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        else window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }

    internal val picture by lazy { CallPicture(this) }
    internal val compact by lazy { CompactCall(this) }
    private val main by lazy { ComposeView(this) }

    private fun showPicture(active: Boolean) {
        if (active) compact.show(Calls.current)
        main.visibility = if (active) View.INVISIBLE else View.VISIBLE
        compact.visibility = if (active) View.VISIBLE else View.GONE
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        showPicture(isInPictureInPictureMode)
    }

    override fun onPictureInPictureModeChanged(isInPictureInPictureMode: Boolean, newConfig: Configuration) {
        super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig)
        showPicture(isInPictureInPictureMode)
    }

    override fun onPictureInPictureUiStateChanged(pipState: PictureInPictureUiState) {
        super.onPictureInPictureUiStateChanged(pipState)
        if (Build.VERSION.SDK_INT >= 35 && pipState.isTransitioningToPip) showPicture(true)
    }

    override fun onUserLeaveHint() {
        super.onUserLeaveHint()
        if (Build.VERSION.SDK_INT < 31) picture.enterOnLeave(Calls.current)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        MentionAlerts.receive(intent)
        hideInSwitcher = getPreferences(MODE_PRIVATE).getBoolean("hideInSwitcher", false)
        applyPreviewPolicy()
        val bars = SystemBarStyle.light(android.graphics.Color.TRANSPARENT, android.graphics.Color.BLACK)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        main.setContent { Rble(picture) }
        setContentView(FrameLayout(this).apply {
            addView(main)
            addView(compact)
        })
        showPicture(isInPictureInPictureMode)
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.RESUMED) { AppUpdates.monitor(application) }
        }
        lifecycleScope.launch {
            Calls.flow.collect { state ->
                if (compact.isVisible) {
                    if (!state.inCall && isInPictureInPictureMode) finish()
                    else compact.show(state)
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        MentionAlerts.receive(intent)
    }

    override fun onStop() {
        super.onStop()
        ArtBitmaps.clear()
    }

    override fun onResume() {
        super.onResume()
        Native.command("lifecycle", "state" to "shown")
        showPicture(isInPictureInPictureMode)
        Calls.foreground()
    }

    override fun onPause() {
        Calls.ptt(false)
        Calls.history(null)
        Native.command("lifecycle", "state" to "hidden")
        AdminRequests.clear()
        super.onPause()
    }
}

private val Light = lightColorScheme(
    primary = Color(0xFF4256CA), onPrimary = Color.White, primaryContainer = Color(0xFFE5E9FF),
    onPrimaryContainer = Color(0xFF243685), secondaryContainer = Color(0xFFE5E9FF),
    onSecondaryContainer = Color(0xFF23398C), background = Color(0xFFF5F6FC),
    surface = Color.White, onSurface = Color(0xFF19213A), onBackground = Color(0xFF19213A),
    surfaceContainer = Color(0xFFEEF0F8), surfaceContainerLow = Color(0xFFF7F8FD),
    surfaceVariant = Color(0xFFE9ECF6), onSurfaceVariant = Color(0xFF535E78),
    outline = Color(0xFF747E98), outlineVariant = Color(0xFFDDE1EF),
    tertiary = Color(0xFF087558), tertiaryContainer = Color(0xFFD3F6E9), onTertiaryContainer = Color(0xFF08533E),
)
internal val colors @Composable get() = MaterialTheme.colorScheme
internal val LocalMemberQuality = compositionLocalOf { true }
internal val LocalMediaReady = compositionLocalOf { false }
internal val LocalEmojiFont = staticCompositionLocalOf<FontFamily> { FontFamily.Default }

@Composable
internal fun Glyph(id: Int, label: String? = null, size: Int = 22, color: Color = LocalContentColor.current) {
    Icon(painterResource(id), label, Modifier.size(size.dp), tint = color)
}

@Composable
internal fun Brand(size: Int) {
    Image(painterResource(R.drawable.rble), null, Modifier.size(size.dp).clip(RoundedCornerShape((size / 4).dp)))
}

@Composable
internal fun Monogram(name: String, talking: Boolean = false, size: Int = 40, asset: Long? = null, worn: Worn = Worn()) {
    val initial = if (name.isEmpty()) "R" else name.substring(0, name.offsetByCodePoints(0, 1))
    Box(Modifier.size(size.dp).background(if (talking) colors.tertiary else colors.primaryContainer, CircleShape),
        contentAlignment = Alignment.Center) {
        Text(initial, color = if (talking) colors.onTertiary else colors.onPrimaryContainer,
            fontSize = (size * 0.4f).sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
        val face = worn.avatar ?: asset?.let { DecorationKey(it, 0) }
        decoration(face)?.let {
            Art(it.base, Modifier.size((size - 4).dp).clip(CircleShape), cover = true)
        }
        decoration(worn.frame)?.let { frame ->
            val layout = Modifier.requiredSize((size * 1.16f).dp)
            Art(frame.base, layout)
            frame.layers.forEach { Art(it, layout) }
        }
    }
}

@Composable
internal fun Small(text: String, modifier: Modifier = Modifier, maxLines: Int = 2) {
    Text(text, modifier, color = colors.onSurfaceVariant, fontSize = 13.sp, lineHeight = 19.sp,
        maxLines = maxLines, overflow = TextOverflow.Ellipsis)
}

@Composable
internal fun Heading(text: String) = Text(text, fontSize = 22.sp, fontWeight = FontWeight.Bold)

@Composable
internal fun Pane(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Surface(modifier.fillMaxWidth(), shape = RoundedCornerShape(20.dp), color = colors.surface) {
        Column(content = content)
    }
}

private enum class Tab(val label: String, val icon: Int) {
    Channels("会话", R.drawable.ic_radio), Chat("消息", R.drawable.ic_messages_square), Profile("我的", R.drawable.ic_user_round)
}

@Composable
private fun Rble(picture: CallPicture) {
    val state by Calls.flow.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val emoji = remember { FontFamily(android.graphics.Typeface.createFromAsset(context.assets, "OpenMoji.ttf")) }
    val snackbar = remember { SnackbarHostState() }
    val account = state.account
    var tab by rememberSaveable(account?.id) { mutableStateOf(Tab.Channels) }
    val link = MentionAlerts.pending
    LaunchedEffect(link, account?.id, state.places != null, state.chat?.destination) {
        if (link == null || account == null || state.places == null) return@LaunchedEffect
        if (link.account != account.id || link.host != state.host ||
            state.places.orEmpty().none { it.destination == link.dest.copy(topic = null) && it.mode != "voice_only" }) {
            MentionAlerts.consume()
            return@LaunchedEffect
        }
        if (Calls.browse(link.dest)) {
            tab = Tab.Chat
            val page = Calls.current.chat
            if (page?.destination == link.dest) {
                MentionAlerts.consume()
                Calls.chat(page, obj("kind" to "locate", "id" to link.message))
            }
        } else MentionAlerts.consume()
    }
    LaunchedEffect(state.phase, state.audio.muted, picture.enabled, state.room?.title) {
        picture.refresh(state)
    }
    val alerts = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { }
    var waitingForMic by rememberSaveable { mutableStateOf(false) }
    var requestedNotice by rememberSaveable { mutableStateOf(false) }
    val mic = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (waitingForMic && granted && Calls.current.inCall) Calls.audio(Calls.current.audio.copy(muted = false))
        if (!granted) Calls.notice("麦克风未授权，仍可收听。可在系统设置中允许访问。")
        waitingForMic = false
    }
    val toggleMic: () -> Unit = {
        if (state.audio.muted && !Calls.hasMic()) {
            waitingForMic = true
            mic.launch(Manifest.permission.RECORD_AUDIO)
        } else Calls.audio(state.audio.copy(muted = !state.audio.muted))
    }
    // Keep file confirmations in their sheet. A permission or voice error
    // still follows the member when they leave the file browser.
    val receipt = when {
        ChannelFiles.shown -> ChannelFiles.receipt
        ChannelFiles.saveRequest != null -> "文件已下载，打开服务器文件选择保存位置。"
        else -> ""
    }
    LaunchedEffect(state.notice, receipt) {
        snackbar.currentSnackbarData?.dismiss()
        if (state.notice.isNotEmpty()) {
            snackbar.showSnackbar(state.notice)
            if (Calls.current.notice == state.notice) Calls.notice("")
        } else if (receipt.isNotEmpty()) {
            snackbar.showSnackbar(receipt)
            if (ChannelFiles.receipt == receipt) ChannelFiles.receipt = ""
        }
    }
    LaunchedEffect(ChannelFiles.shown) { if (!ChannelFiles.shown) ChannelFiles.receipt = "" }
    LaunchedEffect(account?.id) {
        if (Build.VERSION.SDK_INT >= 33 && account != null && !requestedNotice && !waitingForMic &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestedNotice = true
            alerts.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }
    val theme = state.theme
    FollowServerIcon(state)
    val palette = remember(theme.accent, theme.tint) {
        val accent = theme.accent?.let { Color(it or 0xFF000000.toInt()) } ?: Light.primary
        val tint = theme.tint?.let { Color(it or 0xFF000000.toInt()) } ?: Light.primaryContainer
        Light.copy(primary = accent, primaryContainer = tint, secondaryContainer = tint)
    }
    val typography = remember(theme.font) {
        val family = when (theme.font) {
            "mono" -> FontFamily.Monospace
            "rounded" -> FontFamily(android.graphics.Typeface.create("sans-serif-rounded", android.graphics.Typeface.NORMAL))
            else -> FontFamily.Default
        }
        val base = Typography()
        base.copy(bodyMedium = base.bodyMedium.copy(fontFamily = family), bodyLarge = base.bodyLarge.copy(fontFamily = family),
            titleMedium = base.titleMedium.copy(fontFamily = family), titleLarge = base.titleLarge.copy(fontFamily = family))
    }
    MaterialTheme(colorScheme = palette, typography = typography) {
        CompositionLocalProvider(LocalEmojiFont provides emoji, LocalMemberQuality provides theme.memberQuality, LocalMediaReady provides state.media, LocalAnimations provides theme.animations) {
            Scaffold(
                containerColor = colors.background,
                contentWindowInsets = WindowInsets.safeDrawing,
            ) { padding ->
                Box(Modifier.padding(padding).consumeWindowInsets(padding).fillMaxSize(), contentAlignment = Alignment.Center) {
                    if (account == null) Login(state)
                    else key(account.id) {
                        MediaDialog()
                        MediaViewer(state)
                        var manage by remember(account.manages) { mutableStateOf(false) }
                        if (account.manages && manage) Management(state, account) {
                            manage = false
                            Calls.history(null)
                        }
                        val keyboard = WindowInsets.ime.getBottom(androidx.compose.ui.platform.LocalDensity.current) > 0
                        BackHandler(tab != Tab.Channels) {
                            if (tab == Tab.Chat && state.selection?.topic != null) Calls.browse(state.selection?.copy(topic = null))
                            else tab = Tab.Channels
                        }
                        Column(Modifier.widthIn(max = 760.dp).fillMaxSize()) {
                            if (tab != Tab.Chat && !keyboard && !ChannelFiles.shown) {
                                Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp),
                                    horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Brand(36)
                                    Text("Rble", fontSize = 24.sp, fontWeight = FontWeight.ExtraBold, letterSpacing = (-0.75).sp)
                                    Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
                                        verticalAlignment = Alignment.CenterVertically) {
                                        Box(Modifier.size(7.dp).background(if (state.live) colors.tertiary else colors.outline, CircleShape))
                                        Small(state.host, Modifier.weight(1f, fill = false), 1)
                                    }
                                    if (state.media && tab == Tab.Channels) FilesButton()
                                    if (account.manages && tab == Tab.Channels) {
                                        IconButton(onClick = { manage = true }) {
                                            Glyph(R.drawable.ic_shield_check, "管理中心", color = colors.primary)
                                        }
                                    }
                                }
                            }
                            Box(Modifier.fillMaxWidth().weight(1f)) {
                                if (ChannelFiles.shown) FileBrowser() else when (tab) {
                                    Tab.Channels -> ChannelList(state, shortcut = { item ->
                                        when (item) {
                                            "files" -> if (state.media) ChannelFiles.show(null)
                                            "profile", "sound" -> tab = Tab.Profile
                                            "administration" -> if (account.manages) manage = true
                                        }
                                    }) { tab = Tab.Chat }
                                    Tab.Chat -> Conversation(state) { tab = Tab.Channels }
                                    Tab.Profile -> Profile(state, account, picture)
                                }
                            }
                            // Keep file actions reachable while reporting completion.
                            if (ChannelFiles.shown) SnackbarHost(snackbar, Modifier.fillMaxWidth())
                            if (!keyboard) {
                                if (state.inCall) VoiceBar(state, picture, toggleMic) { ChannelFiles.shown = false; tab = Tab.Channels }
                                NavigationBar(containerColor = colors.surface, windowInsets = WindowInsets(0)) {
                                    Tab.entries.forEach { item ->
                                        NavigationBarItem(selected = tab == item && !ChannelFiles.shown, onClick = { ChannelFiles.shown = false; tab = item },
                                            icon = {
                                                BadgedBox(badge = { if (item == Tab.Profile && AppUpdates.label != null) Badge() }) {
                                                    Glyph(item.icon)
                                                }
                                            }, label = { Text(item.label) })
                                    }
                                }
                            }
                        }
                    }
                    if (account == null || !ChannelFiles.shown) SnackbarHost(snackbar, Modifier.align(Alignment.TopCenter).padding(top = if (tab == Tab.Chat) 52.dp else 0.dp)
                        .widthIn(max = 600.dp))
                }
            }
        }
    }
}
