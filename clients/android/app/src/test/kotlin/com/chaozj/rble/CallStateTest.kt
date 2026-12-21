package com.chaozj.rble

import android.media.AudioDeviceInfo
import org.junit.Assert.*
import org.junit.Test

class CallStateTest {
    @Test fun nineSliceGuidesMoveIndividuallyAndCannotCross() {
        val edges = listOf(16, 16, 16, 16)
        assertEquals(listOf(5, 16, 5, 16), edges.fitGuides(96, 21))
        assertEquals(listOf(0, 0, 0, 0), edges.fitGuides(1, 1))
        for ((index, max) in listOf(79, 111, 79, 111).withIndex()) {
            val next = edges.withGuide(index, 999, 128, 96)
            assertEquals(max, next[index])
            assertEquals(0, next.withGuide(index, -1, 128, 96)[index])
            for (i in edges.indices) if (i != index) assertEquals(edges[i], next[i])
        }
    }

    @Test fun titlesAndBadgesAreIndependentlyOrderedWithoutRepeatingTheSameCosmetic() {
        val titles = (1L..17L).map { Grant(it, it, "title", "称号") }
        val badge = Grant(18, 18, "badge", "徽章")
        val bound = Grant(19, 1, "title", "相同称号")
        val grants = titles + badge + bound
        val full = (1L..16L).toList()
        assertNull(titles.last().toggle(grants, full))
        assertEquals(full + 18L, badge.toggle(grants, full))
        assertEquals(full.drop(1) + 19L, bound.toggle(grants, full))
        assertEquals(full.dropLast(1), titles[15].toggle(grants, full))
    }

    @Test fun compactRunsBreakForQuotesPinsWithdrawalAndTimeGaps() {
        val start = Message(10, 1, "测试", 30, false, false, "消息", emptyList(), null, null)
        val next = start.copy(id = 11, at = 329)
        assertTrue(next.groupsAfter(start))
        assertFalse(next.copy(at = 330).groupsAfter(start))
        assertFalse(next.copy(author = 2).groupsAfter(start))
        assertFalse(next.copy(platform = "android").groupsAfter(start.copy(platform = "ios")))
        assertFalse(next.copy(quoteId = 10).groupsAfter(start))
        assertFalse(next.copy(pinned = true).groupsAfter(start))
        assertFalse(next.groupsAfter(start.copy(text = null)))
        assertFalse(next.copy(floor = 2).groupsAfter(start))
    }

    @Test fun positionsRespectReverseChatOrderAndForumHeaders() {
        fun row(id: Long, floor: Int?) = Message(id, 1, "测试", 1, false, false, "消息", emptyList(), null, null, floor = floor)
        val chat = Chat(2, "fixture", "", "", true, false, false, true, emptyList(),
            listOf(row(1, 1), row(8, 7), row(10, 8)))
        assertEquals(2, chat.displayIndex(1))
        assertEquals(0, chat.displayIndex(10))
        assertNull(chat.displayIndex(9))
        val thread = chat.copy(topic = Topic(1, "", emptyList(), "", "", 7, 10, false, false, false))
        assertEquals(0, thread.displayIndex(1))
        assertEquals(3, thread.displayIndex(8))
        assertEquals(3, thread.copy(older = false).displayIndex(10))
        assertEquals(2, thread.copy(messages = thread.messages.drop(1)).displayIndex(8))
        val pending = CallState(chat = chat, selection = chat.destination, messagePosition = MessagePosition(8, 10))
        assertNull(pending.selecting(thread.destination).messagePosition)
    }

    @Test fun legacyRouteOnlyOffersSwitchableDevicesAndNeverConfusesA2dpWithSco() {
        val receiver = CallDevice(1, AudioDeviceInfo.TYPE_BUILTIN_EARPIECE)
        val speaker = CallDevice(2, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
        val wired = CallDevice(3, AudioDeviceInfo.TYPE_WIRED_HEADSET)
        val sco = CallDevice(4, AudioDeviceInfo.TYPE_BLUETOOTH_SCO)
        val media = CallDevice(5, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP)
        val phone = listOf(receiver, speaker, media)
        val initial = legacyRoute(phone, speakerOn = false, scoOn = false)
        assertEquals(receiver, initial.actual)
        assertEquals(speaker, initial.preferred())
        assertFalse(media in initial.choices)
        val plugged = legacyRoute(phone + wired, speakerOn = true, scoOn = false)
        assertEquals(speaker, plugged.actual)
        assertEquals(wired, plugged.preferred())
        assertFalse(receiver in plugged.choices)
        assertEquals(wired, legacyRoute(phone + wired, false, false).actual)
        assertEquals(sco, legacyRoute(phone + sco, false, false).preferred())
        assertEquals(initial, legacyRoute(phone + sco, false, false, canStartSco = false))
        assertEquals(sco, legacyRoute(phone + sco, false, true, canStartSco = false).actual)
        assertEquals(sco, legacyRoute(phone + sco, false, true).actual)
        assertEquals(speaker, legacyRoute(listOf(speaker), false, false).actual)
        assertNull(legacyRoute(emptyList(), false, false).actual)
    }

    @Test fun changingPagesClearsOnlyLocalSuccessNotices() {
        val success = CallState(notice = "已保存", noticeOnPage = true)
        assertTrue(success.selecting(null).notice.isEmpty())
        val warning = CallState(notice = "耳机已断开")
        assertEquals(warning.notice, warning.selecting(null).notice)
    }

    private fun room(id: Long, session: Long = 7) = Room(
        id, session, true, listOf(Lane(null, "分类", "", 0, false, true),
            Lane(id, "大厅", "", 1, true, false)),
        listOf(Member(session, 1, id, "我", "", true, 100),
            Member(8, 2, id + 1, "其他", "", false, 100)))

    @Test fun communicationOutputPrefersConnectedAccessoriesThenSpeaker() {
        val receiver = CallDevice(1, AudioDeviceInfo.TYPE_BUILTIN_EARPIECE)
        val speaker = CallDevice(2, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
        val wired = CallDevice(3, AudioDeviceInfo.TYPE_WIRED_HEADSET)
        val wireless = CallDevice(4, AudioDeviceInfo.TYPE_BLUETOOTH_SCO)
        val phone = CallRoute(receiver, listOf(receiver, speaker))
        assertEquals(speaker, phone.preferred())
        assertEquals(wired, phone.copy(choices = phone.choices + wired).preferred())
        assertEquals(wireless, CallRoute(wireless, phone.choices + wired + wireless).preferred())
        assertEquals(speaker, phone.copy(actual = wireless).preferred())
        assertNull(CallRoute().preferred())
        val call = CallState(route = phone.copy(pending = speaker.id))
        assertEquals("听筒", call.route.actual?.name)
        assertEquals(call.route, call.voice("connected", room(9), 400).route)
        assertEquals(CallRoute(), call.voice("offline", null, 0).route)
    }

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

    @Test fun onlyOwnerEditsDefaultPermissionsAndNobodyEditsOwner() {
        val admin = Account(1, "mobile", "测试", "", 0, permissions = 0xffffffL, roles = listOf(1, 3))
        val owner = admin.copy(roles = listOf(1, 2))
        assertFalse(admin.canEditRolePermissions(1, true, true))
        assertFalse(admin.canOverride("role", 1))
        assertTrue(admin.canOverride("user", 1))
        assertFalse(owner.canEditRolePermissions(1, false, true))
        assertTrue(owner.canEditRolePermissions(1, true, true))
        assertTrue(owner.canOverride("role", 1))
        assertFalse(owner.canManageRole(1, 0, 3841, 1000000))
        assertFalse(owner.canEditRolePermissions(2, true, false))
        assertFalse(owner.canOverride("role", 2))
        assertTrue(admin.canEditRolePermissions(4, true, false))
        assertFalse(admin.canEditRolePermissions(4, false, false))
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
