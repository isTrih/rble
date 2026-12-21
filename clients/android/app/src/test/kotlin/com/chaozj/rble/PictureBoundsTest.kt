package com.chaozj.rble

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.IntSize
import org.junit.Assert.*
import org.junit.Test

class PictureBoundsTest {
    @Test fun photoGeometryIsAvailableBeforeLoadingAndStaysBounded() {
        assertNull(PhotoSize.checked(0, 10))
        assertNull(PhotoSize.checked(10, 8193))
        assertEquals(1.5f, PhotoSize.fallback.aspect, .001f)
        val wide = requireNotNull(PhotoSize.checked(1920, 1080))
        assertEquals(300f, wide.displayWidth, .01f)
        assertEquals(168.75f, wide.displayWidth / wide.aspect, .01f)
        val tall = requireNotNull(PhotoSize.checked(1, 8192))
        assertTrue(tall.displayWidth / tall.aspect <= 272f)
        assertEquals(128f, PhotoSize(128, 128).displayWidth, .01f)
    }

    @Test fun widePhotoInPortraitKeepsOnlyThePhotoInteractive() {
        val rect = pictureBounds(IntSize(360, 720), IntSize(1080, 540), 1f, Offset.Zero)
        assertTrue(Offset(30f, 280f) in rect)
        assertFalse(Offset(30f, 260f) in rect)
        assertFalse(Offset(350f, 451f) in rect)
    }

    @Test fun zoomAndPanMoveTheHitArea() {
        val rect = pictureBounds(IntSize(720, 360), IntSize(600, 1200), 2f, Offset.Zero)
        assertTrue(Offset(400f, 180f) in rect)
        assertFalse(Offset(150f, 200f) in rect)
        val moved = pictureBounds(IntSize(200, 300), IntSize(300, 300), 2f, Offset(-40f, 30f))
        assertEquals(60f, moved.center.x, 0.1f)
        assertEquals(180f, moved.center.y, 0.1f)
    }
}
