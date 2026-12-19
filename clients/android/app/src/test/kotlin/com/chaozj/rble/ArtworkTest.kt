package com.chaozj.rble

import org.junit.Assert.*
import org.junit.Test

class ArtworkTest {
    @Test fun narrowDestinationsRetainTheirCenter() {
        assertArrayEquals(intArrayOf(0, 0, 1, 1), sliceAxis(8, 8, 1f, 1))
        assertArrayEquals(intArrayOf(0, 0, 72, 72), sliceAxis(0, 0, 3f, 72))
        val source = sliceAxis(12, 4, 0.5f, 20)
        assertArrayEquals(intArrayOf(0, 6, 18, 20), source)
        for (length in 1..100) {
            val dst = destinationAxis(12, 4, source, 3f, length)
            assertEquals(0, dst.first())
            assertTrue(dst[1] in 0 until dst[2])
            assertTrue(dst[2] <= length)
            assertEquals(length, dst.last())
        }
    }

    @Test fun downsampledAnimationLeavesNoBlankEdges() {
        val sprite = sliceAxis(2, 8, 0.125f, 9)
        assertArrayEquals(intArrayOf(0, 0, 8, 9), sprite)
        assertArrayEquals(intArrayOf(0, 0, 34, 50), destinationAxis(2, 8, sprite, 2f, 50))
        val tiny = sliceAxis(3, 5, 0.05f, 1)
        assertArrayEquals(intArrayOf(0, 0, 50, 50), destinationAxis(3, 5, tiny, 2f, 50))
    }
}
