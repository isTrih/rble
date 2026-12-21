package com.chaozj.rble

import android.graphics.Bitmap
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.unit.dp
import java.io.File
import org.junit.Rule
import org.junit.Test

class SliceEditorTest {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()

    @Test fun dragEachEdgeInScrollingForm() {
        val edges = mutableStateOf(listOf(16, 16, 16, 16))
        val file = File.createTempFile("stretch", ".png", compose.activity.cacheDir)
        try {
            val image = Bitmap.createBitmap(128, 96, Bitmap.Config.ARGB_8888)
            image.eraseColor(0xff46d5bc.toInt())
            file.outputStream().use { image.compress(Bitmap.CompressFormat.PNG, 100, it) }
            image.recycle()
            compose.runOnUiThread {
                val activity = compose.activity
                check(Calls.current.account == null)
                activity.setContentView(ComposeView(activity).apply {
                    setContent {
                        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(24.dp)) {
                            SliceEditor(file.path, 128, 96, edges.value) { edges.value = it }
                            Spacer(Modifier.height(600.dp))
                        }
                    }
                })
            }
            fun drag(i: Int, length: Float) {
                compose.onNodeWithTag("slice-guide-$i").performTouchInput {
                    val horizontal = i % 2 == 0
                    val point = if (i < 2) .34f else .66f
                    val start = if (horizontal) Offset(width * point, centerY) else Offset(centerX, height * point)
                    val d = if (i == 1 || i == 2) -length else length
                    swipe(start, start + if (horizontal) Offset(0f, d) else Offset(d, 0f), 240)
                }
                compose.waitForIdle()
            }
            for (side in 0..3) {
                val before = edges.value
                drag(side, 58f)
                val after = edges.value
                check(after[side] > before[side]) { "Guide $side did not move" }
                check((0..3).all { it == side || before[it] == after[it] })
            }
            for (side in 0..1) {
                drag(side, 1600f)
                val before = edges.value
                check(before[side] + before[side + 2] == if (side == 0) 95 else 127)
                drag(side, -80f)
                check(edges.value[side] < before[side]) { "Cannot separate two adjacent guides" }
                check(edges.value[side + 2] == before[side + 2])
            }
        } finally { file.delete() }
    }
}
