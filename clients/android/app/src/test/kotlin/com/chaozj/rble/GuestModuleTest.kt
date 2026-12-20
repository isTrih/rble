package com.chaozj.rble

import java.io.ByteArrayInputStream
import org.junit.Assert.*
import org.junit.Test

class GuestModuleTest {
    @Test fun partialReadsRespectTheModuleLimitOnEverySdk() {
        val header = byteArrayOf(0, 97, 115, 109, 1, 0, 0, 0)
        val full = header.copyOf(1024 * 1024)
        val stream = object : ByteArrayInputStream(full) {
            override fun read(b: ByteArray, off: Int, len: Int) = super.read(b, off, minOf(len, 31))
        }
        assertArrayEquals(full, readGuestModule(stream))
        assertArrayEquals(header, readGuestModule(header.inputStream()))
        assertNull(readGuestModule(full.copyOf(full.size + 1).inputStream()))
        assertNull(readGuestModule(header.copyOf(7).inputStream()))
        assertNull(readGuestModule(ByteArray(8).inputStream()))
    }
}
