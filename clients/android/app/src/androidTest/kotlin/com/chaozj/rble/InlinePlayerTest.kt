package com.chaozj.rble

import android.view.MotionEvent
import android.os.SystemClock
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.core.view.children
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.TimeUnit
import org.junit.Assume.assumeTrue
import org.junit.Test

/** Opt-in guest playback in the disposable emulator only. Never part of offline CI. */
class InlinePlayerTest {
    @Test fun playGuestVideoInsideMessage() {
        assumeTrue(BuildConfig.DEBUG && InstrumentationRegistry.getArguments().getString("player") == "online")
        val src = "https://player.bilibili.com/player.html?isOutside=true&bvid=BV1Y3mfzdEeC&autoplay=0"
        val link = requireNotNull(VideoLink.checked(src, "视频"))
        ActivityScenario.launch(MainActivity::class.java).use { scene ->
            scene.onActivity { activity ->
                check(!Calls.current.inCall && Calls.current.account == null)
                activity.setContentView(ComposeView(activity).apply {
                    setContent { Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { InlinePlayer(link) } }
                })
            }
            fun find(v: View): WebView? = when (v) {
                is WebView -> v
                is ViewGroup -> v.children.firstNotNullOfOrNull(::find)
                else -> null
            }
            fun probe(js: String): Boolean {
                val result = ArrayBlockingQueue<Boolean>(1)
                scene.onActivity {
                    val view = find(it.window.decorView)
                    if (view == null) result.offer(false)
                    else view.evaluateJavascript(js) { value -> result.offer(value == "true") }
                }
                return result.poll(3, TimeUnit.SECONDS) == true
            }
            fun waitFor(js: String) = (1..32).any { Thread.sleep(500); probe(js) }
            check(waitFor("""(() => {
                const v = document.querySelector('video')
                return !!v && v.offsetHeight > 0 && !!document.querySelector('#w-player') &&
                    /[0-9]+:[0-9]{2}/.test(document.body.innerText)
            })()""")) { "No guest poster" }
            check(probe("document.querySelector('video').paused")) { "Unexpected autoplay" }
            scene.onActivity {
                val view = requireNotNull(find(it.window.decorView))
                val now = SystemClock.uptimeMillis()
                for (action in listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP)) {
                    val event = MotionEvent.obtain(now, SystemClock.uptimeMillis(), action, view.width / 2f, view.height / 2f, 0)
                    try { view.dispatchTouchEvent(event) } finally { event.recycle() }
                }
            }
            check(waitFor("(()=>{const v=document.querySelector('video');return !!v && !v.paused && v.videoWidth>0 && v.currentTime>1})()")) { "No decoded video after play" }
        }
    }
}
