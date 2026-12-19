package com.chaozj.rble

import org.junit.Assert.*
import org.junit.Test

class CallStateTest {
    private fun room(id: Long, session: Long = 7) = Room(
        id, session, true, listOf(Lane(null, "分类", "", 0, false, true),
            Lane(id, "大厅", "", 1, true, false)),
        listOf(Member(session, 1, id, "我", "", true, 100, ""),
            Member(8, 2, id + 1, "其他", "", false, 100, "")))

    @Test fun roomsDisplayOnlyPresentMembers() {
        val room = room(0)
        assertEquals("大厅", room.title)
        assertEquals(listOf(room.session), room.people.map { it.session })
        assertFalse(room.lanes.first().canEnter)
    }

    @Test fun switchingChannelsPreservesAudioAndEndsTheOldVisit() {
        val options = AudioOptions(muted = true, deaf = true, ptt = true)
        val before = CallState(phase = "connected", room = room(0), joinedAt = 100,
            audio = options, speaking = setOf(7))
        val next = before.voice("connected", room(9), 200)
        assertEquals(200L, next.joinedAt)
        assertEquals(options, next.audio)
        assertTrue(next.speaking.isEmpty())
        assertTrue(next.inCall)
        assertEquals("UDP", next.phaseText)
    }

    @Test fun reconnectingDoesNotResetTheChannelClockOrExposeOldMessages() {
        val chat = Chat(0, "fixture", "", "", true, false, false, false, emptyList(), emptyList())
        val before = CallState(phase = "connected", room = room(0), joinedAt = 100,
            chat = chat, speaking = setOf(7))
        val retry = before.voice("reconnecting", null, 150)
        assertTrue(retry.inCall)
        assertNull(retry.chat)
        assertTrue(retry.speaking.isEmpty())
        val after = retry.voice("connected", room(0, 10), 200)
        assertEquals(100L, after.joinedAt)
        assertEquals(10L, after.room?.session)
        val offline = after.voice("offline", null, 300)
        assertFalse(offline.inCall)
        assertNull(offline.room)
        assertEquals(0L, offline.joinedAt)
    }
}
