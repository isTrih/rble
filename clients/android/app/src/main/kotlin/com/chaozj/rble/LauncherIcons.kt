package com.chaozj.rble

import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.content.edit
import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

internal object LauncherIcons {
    private val aliases = mapOf("default" to "Classic", "mint" to "Mint", "sunset" to "Sunset")
    private var choice by mutableStateOf<Boolean?>(null)
    fun follow(context: Context) = choice ?: context.getSharedPreferences("display", Context.MODE_PRIVATE)
        .getBoolean("server_icon", true)
    fun follow(context: Context, enabled: Boolean) {
        choice = enabled
        context.getSharedPreferences("display", Context.MODE_PRIVATE).edit { putBoolean("server_icon", enabled) }
    }

    // API 33+ applies this batch atomically. Never disable MainActivity,
    // restart the application or leave a window without a launcher entry.
    fun apply(context: Context, id: String) {
        val selected = aliases[id] ?: aliases.getValue("default")
        val manager = context.packageManager
        val updates = aliases.values.mapNotNull { name ->
            val component = ComponentName(context.packageName, context.packageName + ".launcher." + name)
            val active = when (manager.getComponentEnabledSetting(component)) {
                PackageManager.COMPONENT_ENABLED_STATE_DEFAULT -> name == "Classic"
                PackageManager.COMPONENT_ENABLED_STATE_ENABLED -> true
                else -> false
            }
            if (active == (name == selected)) return@mapNotNull null
            component to if (name == selected) PackageManager.COMPONENT_ENABLED_STATE_ENABLED else PackageManager.COMPONENT_ENABLED_STATE_DISABLED
        }
        if (updates.isEmpty()) return
        if (Build.VERSION.SDK_INT >= 33) {
            manager.setComponentEnabledSettings(updates.map { (component, state) ->
                PackageManager.ComponentEnabledSetting(component, state, PackageManager.DONT_KILL_APP)
            })
        } else {
            // Pre-33 has no atomic batch. Install the new entry first. A
            // subsequent call also repairs interrupted switches with two icons.
            for ((component, state) in updates.sortedBy { it.second != PackageManager.COMPONENT_ENABLED_STATE_ENABLED }) {
                manager.setComponentEnabledSetting(component, state, PackageManager.DONT_KILL_APP)
            }
        }
    }
}

@Composable
internal fun ServerIconOption() {
    val context = LocalContext.current
    Option("图标跟随服务器", LauncherIcons.follow(context)) { LauncherIcons.follow(context, it) }
}

@Composable
internal fun FollowServerIcon(state: CallState) {
    val context = LocalContext.current.applicationContext
    val active by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val follow = LauncherIcons.follow(context)
    val signedIn = state.account != null
    val target = when {
        !follow -> "default"
        signedIn && state.theme.received -> state.theme.preset
        !signedIn && state.ready && !state.resume && !state.busy -> "default"
        else -> null
    }
    LaunchedEffect(target, active, state.inCall) {
        if (target == null || active != Lifecycle.State.RESUMED || state.inCall) return@LaunchedEffect
        delay(650)
        if (Calls.current.inCall) return@LaunchedEffect
        val ok = withContext(Dispatchers.IO) { runCatching { LauncherIcons.apply(context, target) }.isSuccess }
        if (!ok) Calls.notice("系统未能更换图标，已保留原图标。")
    }
}
