package com.chaozj.rble

import org.junit.Assert.*
import org.junit.Test

class VideoLinkTest {
    @Test fun allowOnlyTheCoresPlayerURLs() {
        val src = "https://player.bilibili.com/player.html?isOutside=true&bvid=BV1Y3mfzdEeC&autoplay=0"
        assertEquals(src, VideoLink.checked(src, "视频")?.src)
        assertNotNull(VideoLink.checked("$src&page=2", "第二集"))
        for (unsafe in listOf(src.replace(".com/", ".com.example/"), "$src&autoplay=1",
            "$src#fragment", "$src\" onload=\"x", src.replace("https:", "http:"), "about:blank")) {
            assertNull(VideoLink.checked(unsafe, "视频"))
        }
    }
}
