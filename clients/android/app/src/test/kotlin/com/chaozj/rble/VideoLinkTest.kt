package com.chaozj.rble

import org.junit.Assert.*
import org.junit.Test

class VideoLinkTest {
    @Test fun allowOnlyTheCoresPlayerURLs() {
        val src = "https://player.bilibili.com/player.html?isOutside=true&bvid=BV1Y3mfzdEeC&autoplay=0"
        assertEquals(src, VideoLink.checked(src, "视频")?.src)
        val first = VideoLink.checked(src, "视频")!!
        val part = VideoLink.checked("$src&page=2", "第二集")!!
        val touch = "https://www.bilibili.com/blackboard/webplayer/mbplayer.html?" + src.substringAfter('?')
        assertEquals(touch, first.touchPlayer)
        assertEquals("$touch&p=2", part.touchPlayer)
        assertTrue(part.allows(part.touchPlayer))
        assertFalse(part.allows("$touch&p=3"))
        assertTrue(first.allows(src))
        assertTrue(first.allows(touch))
        assertTrue(part.allows("$touch&page=2&p=2"))
        assertFalse(first.allows("$touch&p=2"))
        assertFalse(part.allows("$touch&page=2&p=3"))
        assertFalse(first.allows(touch.replace("www.", "other.")))
        assertFalse(first.allows(touch.replace("BV1Y3mfzdEeC", "BV1Mc411Z7RD")))
        assertFalse(first.allows("$touch&autoplay=1"))
        for (unsafe in listOf(src.replace(".com/", ".com.example/"), "$src&autoplay=1",
            "$src#fragment", "$src\" onload=\"x", src.replace("https:", "http:"), "about:blank")) {
            assertNull(VideoLink.checked(unsafe, "视频"))
        }
    }
}
