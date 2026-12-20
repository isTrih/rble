package com.chaozj.rble

import android.content.Intent
import android.os.Build
import android.os.Process
import android.provider.Settings
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import org.junit.Test

class LauncherTest {
    @Test fun installationPromptsOnceWhenTheSystemSupportsIt() {
        val app = InstrumentationRegistry.getInstrumentation().targetContext
        check(app.packageName.endsWith(".debug"))
        val apk = File(app.cacheDir, "RbleUpdates/test.apk")
        val request = app.installRequest(apk)
        if (Build.VERSION.SDK_INT < 37 && !app.packageManager.canRequestPackageInstalls()) {
            check(request.action == Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES)
            check(request.dataString == "package:" + app.packageName)
            check(request.flags == 0)
        } else {
            check(request.action == Intent.ACTION_VIEW)
            check(request.data?.scheme == "content" && request.data?.authority == app.packageName + ".updates")
            check(request.type == "application/vnd.android.package-archive")
            check(request.flags == Intent.FLAG_GRANT_READ_URI_PERMISSION)
            check(runCatching { app.installRequest(File(app.cacheDir, "outside.apk")) }.isFailure)
        }
    }

    @Test fun packageReaderRecognizesTheInstalledSignerAndMinimumSdk() {
        val app = InstrumentationRegistry.getInstrumentation().targetContext
        check(app.packageName.endsWith(".debug"))
        val apk = File(app.applicationInfo.sourceDir)
        val (present, archive) = checkNotNull(app.packageManager.signedPackages(app.packageName, apk))
        check(archive.packageName == app.packageName && archive.longVersionCode == present.longVersionCode)
        check(archive.applicationInfo?.minSdkVersion == 29 && archive.applicationInfo?.targetSdkVersion == 37)
        val signer = checkNotNull(present.signingInfo?.apkContentsSigners?.singleOrNull())
        check(archive.signingInfo?.apkContentsSigners?.singleOrNull() == signer)
        check(app.packageManager.signedPackages(app.packageName, File(app.cacheDir, "missing.apk")) == null)
    }

    @Test fun switchingPresetsLeavesOneEntryAndKeepsTheVoiceProcess() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        check(context.packageName.endsWith(".debug"))
        val id = Process.myPid()
        val query = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER).setPackage(context.packageName)
        fun checkEntry(name: String) {
            @Suppress("DEPRECATION")
            val all = context.packageManager.queryIntentActivities(query, 0)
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
