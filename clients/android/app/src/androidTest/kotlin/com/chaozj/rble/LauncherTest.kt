package com.chaozj.rble

import android.content.Intent
import android.content.pm.PackageManager
import android.os.Process
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Test

class LauncherTest {
    @Test fun switchingPresetsLeavesOneEntryAndKeepsTheVoiceProcess() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        check(context.packageName.endsWith(".debug"))
        val id = Process.myPid()
        val query = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER).setPackage(context.packageName)
        fun checkEntry(name: String) {
            val all = context.packageManager.queryIntentActivities(query, PackageManager.ResolveInfoFlags.of(0))
            val activity = all.single().activityInfo
            check(activity.name.endsWith(".launcher." + name) && activity.targetActivity == MainActivity::class.java.name)
            check(Process.myPid() == id)
        }
        try {
            for ((preset, name) in listOf("mint" to "Mint", "sunset" to "Sunset", "unexpected" to "Classic")) {
                LauncherIcons.apply(context, preset)
                checkEntry(name)
                LauncherIcons.apply(context, preset)
                checkEntry(name)
            }
        } finally {
            LauncherIcons.apply(context, "default")
        }
        checkEntry("Classic")
    }
}
