package com.chaozj.rble

import org.junit.Assert.*
import org.junit.Test

class CallStateTest {
    private fun room(id: Long, session: Long = 7) = Room(
        id, session, true, listOf(Lane(null, "分类", "", 0, false, true),
            Lane(id, "大厅", "", 1, true, false)),
        listOf(Member(session, 1, id, "我", "", true, 100, ""),
            Member(8, 2, id + 1, "其他", "", false, 100, "")))

    @Test fun ordinaryRolesCannotOperateOnProtectedOrHigherRoles() {
        val basic = Account(1, "mobile", "测试", "", 0, permissions = 1L or 1024L)
        assertFalse(basic.manages)
        val admin = basic.copy(permissions = 16L or 1024L, roles = listOf(3))
        assertTrue(admin.manages)
        assertFalse(admin.canManageRole(1, 0, 0, 40))
        assertFalse(admin.canManageRole(2, 0, 0, 40))
        assertFalse(admin.canManageRole(3, 40, 16, 40))
        assertFalse(admin.canManageRole(5, 25, 1L shl 18, 40))
        assertTrue(admin.canManageRole(5, 25, 1024, 40))
    }

    @Test fun channelLayoutMovesWithoutDuplicatesOrDroppingOtherChannels() {
        val before = listOf(Group("A", listOf("1", "2")), Group("B", listOf("3")))
        val groups = before.relocate("1", 1)
        assertEquals(listOf("2"), groups[0].channels)
        assertEquals(listOf("3","1"), groups[1].channels)
        assertEquals(listOf("1","3"), groups[1].channels.move(1, -1))
        assertEquals(listOf("3"), groups.relocate("1", -1)[1].channels)
        assertEquals(before, before.move(0, -1))
    }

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

    @Test fun reconnectingAndLeavingPreserveTheSelectedConversation() {
        val chat = Chat(0, "fixture", "", "", true, false, false, false, emptyList(), emptyList())
        val before = CallState(phase = "connected", room = room(0), joinedAt = 100,
            chat = chat, selection = chat.destination, speaking = setOf(7))
        val retry = before.voice("reconnecting", null, 150)
        assertTrue(retry.inCall)
        assertSame(chat, retry.chat)
        assertSame(chat, retry.voice("connected", room(8), 190).chat)
        assertTrue(retry.speaking.isEmpty())
        val after = retry.voice("connected", room(0, 10), 200)
        assertEquals(100L, after.joinedAt)
        assertEquals(10L, after.room?.session)
        val offline = after.voice("offline", null, 300)
        assertFalse(offline.inCall)
        assertNull(offline.room)
        assertSame(chat, offline.chat)
        assertEquals(chat.destination, offline.selection)
        assertEquals(0L, offline.joinedAt)
    }
}
