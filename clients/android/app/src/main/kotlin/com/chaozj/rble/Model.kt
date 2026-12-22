package com.chaozj.rble

import org.json.JSONObject

internal data class VoiceTuning(
    val quality: String = "balanced", val lowCut: Boolean = false, val listenLowCut: Boolean = false,
) {
    fun json() = obj("quality" to quality, "low_cut" to lowCut, "listen_low_cut" to listenLowCut)
}

internal data class AudioOptions(
    val muted: Boolean = true, val deaf: Boolean = false, val ptt: Boolean = false,
    val denoise: Boolean = true, val echo: Boolean = true, val joinSound: Boolean = true,
    val tuning: VoiceTuning = VoiceTuning(),
) {
    fun json(): JSONObject = obj("muted" to muted, "deaf" to deaf, "push_to_talk" to ptt,
        "noise_suppression" to denoise, "echo_cancellation" to echo, "join_sound" to joinSound,
        "tuning" to tuning.json())
}

internal data class Account(val id: Long, val name: String, val nickname: String, val bio: String, val level: Int,
    val avatar: Long? = null, val permissions: Long = 0, val roles: List<Long> = emptyList(), val worn: Worn = Worn(), val away: Boolean = false,
    val cover: Long? = null,
) {
    fun has(bit: Int) = permissions and (1L shl bit) != 0L
    val manages get() = listOf(1, 2, 3, 4, 5, 6, 7, 14, 15, 16, 17, 18, 19, 21, 22).any(::has)
}
internal data class Destination(val channel: Long, val instance: String, val topic: Long? = null) {
    fun json() = obj("channel" to channel, "instance" to instance, "topic" to topic)
}
internal data class VoiceLink(
    val transport: String, val grade: String, val delay: Int, val loss: Int?, val late: Int?,
) {
    val detail get() = buildString {
        append(when (grade) { "good" -> "良好"; "fair" -> "一般"; else -> "较差" })
        append(if (transport == "udp") " · UDP" else " · TCP / TLS")
        append(" 往返 $delay ms")
        if (loss != null && late != null) append(" · 上行丢包 ${loss / 10.0}% · 迟到 ${late / 10.0}%")
    }
}
internal data class Portrait(val avatar: Long?, val worn: Worn)
internal fun JSONObject.portrait() = optJSONObject("portrait")?.let { Portrait(it.number("avatar_asset_id"), it.equipment()) }
internal data class Occupant(val id: Long, val name: String, val quality: VoiceLink?, val platform: String = "",
    val portrait: Portrait? = null, val managedMute: Boolean? = null, val away: Boolean = false)
private fun occupant(data: JSONObject) = Occupant(data.getLong("id"), data.text("nickname"),
    data.optJSONObject("quality")?.let {
        VoiceLink(it.text("transport"), it.text("grade"), it.getInt("rtt_ms"),
            it.number("loss_per_mille")?.toInt(), it.number("late_per_mille")?.toInt())
    }, data.text("platform"), data.portrait(), data.opt("managed_mute") as? Boolean, data.optBoolean("away"))

internal data class Place(
    val id: Long?, val instance: String, val name: String, val avatar: String, val mode: String,
    val join: Boolean, val browse: Boolean, val announcement: String, val description: String,
    val people: List<Occupant>, val latest: String, val unread: Int,
    val mentions: Int = 0, val mentionTopic: Long? = null,
    val latestId: Long = 0, val latestAt: Long = 0, val latestBy: String = "",
    val peer: Long? = null, val portrait: Portrait? = null, val peerAway: Boolean = false, val icon: Long? = null,
) {
    val destination get() = id?.takeIf { browse }?.let { Destination(it, instance) }
    val forum get() = mode == "forum"
    val direct get() = mode == "direct"
    val excerpt get() = if (direct || latestBy.isBlank() || latest.isBlank()) latest else "$latestBy · $latest"
    val canForward get() = destination != null && !forum && mode != "voice_only"
}
internal data class Topic(
    val id: Long, val title: String, val tags: List<String>, val summary: String, val author: String,
    val replies: Int, val last: Long, val pinned: Boolean, val locked: Boolean, val archived: Boolean,
)
private fun topic(t: JSONObject) = Topic(t.getLong("id"), t.text("title"), t.strings("tags"),
    t.text("summary"), t.text("nickname"), t.getInt("replies"), t.getLong("last_message"),
    t.optBoolean("pinned"), t.optBoolean("locked"), t.optBoolean("archived"))

internal data class Lane(val id: Long?, val name: String, val avatar: String, val depth: Int, val canEnter: Boolean, val voiceOnly: Boolean)
internal data class Member(
    val session: Long, val user: Long?, val channel: Long, val display: String,
    val location: String, val muted: Boolean, val volume: Int, val avatar: Long? = null, val worn: Worn = Worn(),
)
internal data class Room(
    val channel: Long, val session: Long, val udp: Boolean,
    val lanes: List<Lane>, val members: List<Member>,
) {
    val current = lanes.firstOrNull { it.id == channel }
    val title = current?.name ?: "频道 #$channel"
    val people = members.filter { it.channel == channel }
}
internal class RemoteInvite(val device: String, val code: String, val url: String)
internal data class TableRoom(
    val code: String, val game: String, val host: String, val seats: String, val state: String, val target: String,
) {
    val watch get() = state == "playing" || state == "full"
    val status get() = when (state) {
        "waiting" -> "\u7B49\u4EBA\u4E2D"
        "playing" -> "\u8FDB\u884C\u4E2D"
        "full" -> "\u5DF2\u6EE1\u5458"
        "missing" -> "\u5DF2\u7ED3\u675F\u6216\u672A\u516C\u5F00"
        else -> "\u6682\u65F6\u65E0\u6CD5\u8FDE\u63A5"
    }
    val action get() = if (watch) "\u89C2\u6218" else if (state == "waiting") "\u52A0\u5165\u623F\u95F4" else "\u6253\u5F00\u539F\u94FE\u63A5"
}

// Keep lobby updates out of the call state and persisted messages.
internal object Tables {
    private val rooms = androidx.compose.runtime.mutableStateMapOf<String, TableRoom>()
    operator fun get(code: String) = rooms[code]
    fun clear() = rooms.clear()
    fun update(room: TableRoom) {
        if (rooms[room.code] == room) return
        if (rooms.size >= 64 && room.code !in rooms) rooms.remove(rooms.keys.first())
        rooms[room.code] = room
    }
}

internal data class Run(
    val text: String, val bold: Boolean, val italic: Boolean, val strike: Boolean,
    val code: Boolean, val quote: Boolean, val url: String, val mention: String? = null,
    val player: VideoLink? = null,
    val assist: RemoteInvite? = null,
    val table: String? = null,
)
internal data class Card(val title: String, val icon: String, val fields: List<Pair<String, String>>, val url: String)
/** Pixel dimensions come from confirmed uploads. A missing hint must be stable too. */
internal data class PhotoSize(val width: Int, val height: Int) {
    val aspect get() = (width.toFloat() / height).coerceIn(0.2f, 6f)
    val displayWidth get() = minOf(300f, maxOf(52f, width.toFloat()), 272f * aspect)
    companion object {
        val fallback = PhotoSize(204, 136)
        fun checked(width: Int, height: Int) =
            if (width in 1..8192 && height in 1..8192) PhotoSize(width, height) else null
    }
}

internal data class Message(
    val id: Long, val author: Long, val nickname: String, val at: Long, val edited: Boolean,
    val pinned: Boolean, val text: String?, val runs: List<Run>, val quote: String?, val card: Card?,
    val avatar: Long? = null, val files: List<Attachment> = emptyList(), val floor: Int? = null, val worn: Worn = Worn(),
    val quoteId: Long? = null, val platform: String = "",
    val imageSizes: Map<Long, PhotoSize> = emptyMap(),
) {
    val tableCode = runs.firstNotNullOfOrNull { it.table }
    val tableOnly = tableCode != null && files.isEmpty() && runs.all { it.table != null || it.text.isBlank() }
    fun groupsAfter(previous: Message): Boolean = author == previous.author && nickname == previous.nickname &&
        platform == previous.platform && avatar == previous.avatar && worn == previous.worn &&
        at >= previous.at && at - previous.at in 0L until 300L && !pinned && !previous.pinned &&
        quoteId == null && previous.quoteId == null && text != null && previous.text != null &&
        card == null && previous.card == null && floor == null && previous.floor == null
}
// Distinct requests can navigate to the same row twice.
internal class MessagePosition(val target: Long?, val origin: Long?)
internal class MessageMatch(val request: Int, val index: Int, val total: Int, val selected: Long?, val jump: Boolean)
internal data class ReadingPosition(val id: Long, val offset: Int, val latest: Long)
internal data class Chat(
    val channel: Long, val instance: String, val announcement: String, val description: String,
    val send: Boolean, val pin: Boolean, val moderate: Boolean, val older: Boolean,
    val pins: List<Message>, val messages: List<Message>, val upload: Boolean = false,
    val mode: String = "mixed", val createTopic: Boolean = false, val topic: Topic? = null,
    val topics: List<Topic> = emptyList(), val moreTopics: Boolean = false, val peerRead: Long? = null,
    val before: Long? = null,
) {
    val destination get() = Destination(channel, instance, topic?.id)
    val forum get() = mode == "forum" && topic == null

    fun displayIndex(id: Long): Int? {
        val index = messages.binarySearchBy(id) { it.id }
        if (index < 0) return null
        if (topic == null) return messages.lastIndex - index
        if (index == 0 && messages.first().floor == 1) return 0
        // Threads have a replies heading and sometimes a paging sentinel.
        return index + 1 + if (older) 1 else 0
    }
}
internal data class Device(val id: String, val name: String, val current: Boolean, val expires: Long)
internal data class Grant(val id: Long, val cosmetic: Long, val kind: String, val name: String, val art: DecorationKey? = null,
    val title: Emblem? = null) {
    val ordered get() = kind == "title" || kind == "badge"

    fun toggle(grants: List<Grant>, worn: List<Long>): List<Long>? {
        if (id in worn) return worn - id
        // A group and an individual grant can refer to the same item.
        val byId = grants.associateBy { it.id }
        val kept = worn.filterNot { key -> byId[key]?.let { it.cosmetic == cosmetic || (!ordered && it.kind == kind) } == true }
        if (ordered && kept.count { byId[it]?.kind == kind } >= 16) return null
        return kept + id
    }
}
internal data class Connection(val id: Long, val time: Long, val source: String, val ip: String, val region: String)

internal data class ThemeMotion(val path: String, val width: Int, val height: Int, val columns: Int, val delays: List<Long>)
internal data class ServerTheme(
    val accent: Int? = null, val tint: Int? = null, val font: String = "",
    val welcome: String = "", val memberQuality: Boolean = true, val animations: Boolean = true,
    val shortcuts: List<String> = emptyList(), val preset: String = "default", val iconUpdate: Boolean = false, val received: Boolean = false,
    val background: String = "", val splash: String = "", val motion: ThemeMotion? = null,
)
internal data class CallState(
    val theme: ServerTheme = ServerTheme(),
    val host: String = "chat.trih.top", val ready: Boolean = false, val busy: Boolean = false,
    val resetRevision: Int = 0, val changingStatus: Boolean = false,
    val resume: Boolean = false, val account: Account? = null,
    val phase: String = "offline", val room: Room? = null, val joinedAt: Long = 0,
    val speaking: Set<Long> = emptySet(), val audio: AudioOptions = AudioOptions(),
    val route: CallRoute = CallRoute(),
    val inputFailed: Boolean = false, val outputFailed: Boolean = false, val live: Boolean = false,
    val places: List<Place>? = null, val selection: Destination? = null,
    val historyTarget: Long? = null, val moreHistory: Boolean = false, val directory: JSONObject? = null, val profile: JSONObject? = null,
    val chat: Chat? = null, val receipt: Pair<String, Boolean>? = null,
    val profileResult: Pair<Int, Boolean>? = null,
    val messagePosition: MessagePosition? = null,
    val match: MessageMatch? = null,
    val reading: ReadingPosition? = null,
    val devices: List<Device> = emptyList(), val history: List<Connection> = emptyList(),
    val grants: List<Grant> = emptyList(), val worn: List<Long> = emptyList(),
    val debugEnabled: Boolean = true, val debugPath: String = "", val debugExport: Int = 0,
    val diagnostics: String = "", val notice: String = "", val noticeOnPage: Boolean = false,
    val inputCallbacks: Long = 0, val outputCallbacks: Long = 0,
    val media: Boolean = false,
) {
    fun selecting(destination: Destination?) = copy(selection = destination, chat = null, messagePosition = null, match = null, reading = null,
        notice = if (noticeOnPage) "" else notice, noticeOnPage = false)
    val canAvatar get() = media && account?.has(11) == true
    val selected get() = places?.firstOrNull { it.instance == selection?.instance }
    val inCall get() = phase != "offline"
    val phaseText get() = when (phase) {
        "connecting" -> "正在连接"
        "reconnecting" -> "正在重连"
        "connected" -> if (room?.udp == true) "UDP" else "TCP"
        else -> "未连接"
    }
}

internal fun CallState.voice(phase: String, room: Room?, at: Long): CallState {
    if (phase == "offline") return copy(phase = phase, room = null, joinedAt = 0, route = CallRoute(),
        inputFailed = false, outputFailed = false, speaking = emptySet(), diagnostics = "")
    if (room == null) return copy(phase = phase, speaking = emptySet())
    val same = room.channel == this.room?.channel && joinedAt > 0
    return copy(phase = phase, room = room, joinedAt = if (same) joinedAt else at,
        speaking = if (same && room.session == this.room.session) speaking else emptySet())
}

internal fun obj(vararg fields: Pair<String, Any?>) =
    JSONObject().apply { fields.forEach { (key, value) -> put(key, value) } }
internal fun JSONObject.text(key: String) = if (isNull(key)) "" else getString(key)
internal fun JSONObject.number(key: String) = if (isNull(key)) null else getLong(key)
internal fun JSONObject.ids(key: String) = optJSONArray(key)?.let { a -> List(a.length()) { a.getLong(it) } }.orEmpty()
internal fun JSONObject.strings(key: String) = optJSONArray(key)?.let { a -> List(a.length()) { a.getString(it) } }.orEmpty()
internal fun <T> JSONObject.rows(key: String, map: (JSONObject) -> T): List<T> =
    optJSONArray(key)?.let { a -> List(a.length()) { map(a.getJSONObject(it)) } }.orEmpty()

private fun room(r: JSONObject) = Room(
    r.getLong("current"), r.getLong("session"), r.getBoolean("udp"),
    r.rows("navigation") { lane -> Lane(lane.number("id"), lane.getString("name"), lane.text("avatar"),
        lane.getInt("depth"), lane.getBoolean("can_enter"), lane.getBoolean("voice_only")) },
    r.rows("members") { peer ->
        val worn = peer.equipment()
        Member(peer.getLong("session"), peer.number("user_id"), peer.getLong("channel"), peer.getString("display"),
            peer.text("flag") + peer.text("region"), peer.getBoolean("muted") || peer.getBoolean("self_muted")
                || peer.getBoolean("suppressed"), peer.getInt("volume"), peer.number("avatar_asset_id"), worn)
    },
)

private fun message(item: JSONObject): Message {
    val content = item.optJSONObject("content")
    val quote = item.optJSONObject("quote")?.let { it.text("nickname") + " · " + it.text("summary").ifEmpty { "消息已撤回" } }
    val card = content?.optJSONObject("card")?.let { c ->
        Card(c.text("title"), c.text("icon"), c.rows("fields") { it.text("label") to it.text("value") }, c.text("url"))
    }
    val runs = content?.rows("runs") { r -> Run(r.text("text"), r.optBoolean("bold"),
        r.optBoolean("italic"), r.optBoolean("strike"), r.optBoolean("code"), r.optBoolean("quote"), r.text("url"),
        r.optJSONObject("mention")?.let { mention ->
            when (val kind = mention.text("kind")) {
                "everyone" -> "@{all}"
                "member", "role" -> mention.number("id")?.let { "@{$kind:$it}" }
                else -> null
            }
        }, r.optJSONObject("player")?.let { VideoLink.checked(it.text("src"), it.text("label")) },
        r.optJSONObject("assist")?.let { RemoteInvite(it.text("device"), it.text("code"), it.text("url")) },
        r.text("table").ifEmpty { null }) }.orEmpty()
    return Message(item.getLong("id"), item.getLong("author"), item.text("nickname"), item.getLong("created_at"),
        !item.isNull("edited_at"), item.getBoolean("pinned"), content?.text("text"), runs, quote, card,
        item.number("avatar_asset_id"), content?.rows("attachments", Attachment::parse).orEmpty(), item.number("floor")?.toInt(), item.equipment(),
        item.optJSONObject("quote")?.number("id"), item.text("platform"),
        content?.rows("image_sizes") { size ->
            val id = size.optLong("upload_id")
            PhotoSize.checked(size.optInt("width"), size.optInt("height"))?.takeIf { id > 0 }?.let { id to it }
        }.orEmpty().filterNotNull().toMap())
}

private fun chat(s: JSONObject): Chat {
    val channel = s.getJSONObject("channel")
    val profile = channel.getJSONObject("profile")
    val access = s.getJSONObject("access")
    return Chat(channel.getLong("id"), channel.getString("instance"), profile.text("announcement"), profile.text("description"),
        access.getBoolean("send"), access.getBoolean("pin"), access.getBoolean("moderate"), !s.isNull("before"),
        s.rows("pins", ::message), s.rows("messages", ::message), access.optBoolean("upload"),
        profile.text("mode"), access.optBoolean("create_topic"), s.optJSONObject("topic")?.let(::topic),
        s.rows("topics", ::topic), !s.isNull("more_topics"), s.number("peer_read"), s.number("before"))
}

internal typealias Change = (CallState) -> CallState
private fun change(block: Change) = block

/** Keep message decoding off both the main and the audio threads. Apply only
 * immutable projections on main, in order, without polling the Rust worker. */
internal fun decodeUpdate(event: JSONObject): Change? = when (event.getString("type")) {
    "connection_check" -> {
        val id = event.getInt("request")
        fun reading(line: JSONObject) = CheckReading(line.getBoolean("ok"), line.getString("text"))
        val report = CheckReport(reading(event.getJSONObject("accounts")), reading(event.getJSONObject("voice")),
            event.optJSONObject("udp")?.let(::reading))
        change { DeviceCheck.report(id, report); it }
    }
    "sound_check" -> {
        val id = event.getInt("request")
        val s = event.getJSONObject("state")
        val sample = CheckSample(s.getString("phase"), s.getInt("progress").coerceIn(0, 100), s.getInt("level").coerceIn(0, 100))
        change { DeviceCheck.sample(id, sample); it }
    }
    "ready" -> change { it.copy(host = event.getString("host"), ready = true, resume = event.getBoolean("resumable")) }
    "busy" -> change { it.copy(busy = event.getBoolean("active")) }
    "password_reset" -> change {
        it.copy(changingStatus = it.changingStatus && event.text("type") != "failure", notice = event.text("message"), noticeOnPage = true, resetRevision = it.resetRevision + 1)
    }
    "appearance" -> {
        val p = event.getJSONObject("theme")
        val theme = ServerTheme(
            p.number("accent")?.toInt(), p.number("tint")?.toInt(), p.text("font"),
            p.text("welcome"), p.getBoolean("member_quality"), p.getBoolean("animations"),
            p.strings("shortcuts"), p.getString("preset_icon_id"), p.getBoolean("icon_update_required"), received = true,
            background = p.text("background"), splash = p.text("splash"),
            motion = p.motion(),
        )
        change { if (it.account == null) it else it.copy(theme = theme) }
    }
    "table_preview" -> {
        val t = event.getJSONObject("table")
        val room = TableRoom(t.text("code"), t.text("game"), t.text("host"), t.text("seats"), t.text("state"), t.text("target"))
        change { if (it.account != null) Tables.update(room); it }
    }
    "member_card" -> {
        val card = event.optJSONObject("card")?.let { MemberProfile(it) }
        val request = event.getInt("request")
        change { MemberCards.receive(request, card); it }
    }
    "account" -> {
        val u = event.getJSONObject("user")
        val user = Account(u.getLong("id"), u.text("username"), u.text("nickname"), u.text("bio"), u.getInt("level"), u.number("avatar_asset_id"),
            u.optLong("permissions"), u.ids("roles"), u.equipment(), u.optBoolean("away"), u.number("cover_asset_id"))
        change { state ->
            val allowed = state.historyTarget == user.id || user.has(18)
            state.copy(account = user, changingStatus = false, historyTarget = state.historyTarget.takeIf { allowed },
                history = if (allowed) state.history else emptyList(), moreHistory = allowed && state.moreHistory,
                directory = state.directory.takeIf { user.has(19) }, profile = state.profile.takeIf { user.has(19) })
        }
    }
    "signed_out" -> change { Tables.clear(); CallState(host = it.host, ready = true) }
    "mention" -> {
        val d = event.getJSONObject("destination")
        val destination = Destination(d.getLong("channel"), d.getString("instance"), d.number("topic"))
        val message = event.getLong("message")
        change { Calls.mention(it, destination, message); it }
    }
    "preferences" -> {
        val o = event.getJSONObject("options")
        val t = o.optJSONObject("tuning")
        val audio = AudioOptions(o.getBoolean("muted"), o.getBoolean("deaf"), o.getBoolean("push_to_talk"),
            o.getBoolean("noise_suppression"), o.getBoolean("echo_cancellation"), o.optBoolean("join_sound", true),
            VoiceTuning(t?.optString("quality", "balanced") ?: "balanced",
                t?.optBoolean("low_cut") == true, t?.optBoolean("listen_low_cut") == true))
        change { it.copy(audio = audio) }
    }
    "voice" -> {
        val phase = event.getString("phase")
        val room = event.optJSONObject("room")?.let(::room)
        val at = System.currentTimeMillis()
        change { it.voice(phase, room, at) }
    }
    "community" -> {
        val places = event.rows("items") { p -> Place(p.number("id"), p.text("instance"), p.text("name"),
            p.text("avatar"), p.text("mode"), p.optBoolean("can_join"), p.optBoolean("can_browse"),
            p.text("announcement"), p.text("description"), p.rows("members", ::occupant),
            p.text("latest"), p.optInt("unread"), p.optInt("mentions"), p.number("mention_topic"),
            p.optLong("latest_id"), p.optLong("latest_at"), p.text("latest_by"), p.number("peer_id"), p.portrait(), p.optBoolean("peer_away"), p.number("icon_upload_id")) }
        change { state ->
            val valid = places.any { it.destination != null && it.destination == state.selection?.copy(topic = null) }
            state.copy(places = places, selection = state.selection.takeIf { valid }, chat = state.chat.takeIf { valid },
                messagePosition = state.messagePosition.takeIf { valid }, match = state.match.takeIf { valid },
                reading = state.reading.takeIf { valid })
        }
    }
    "targets" -> {
        val request = event.getInt("request")
        val choices = event.rows("items") { value ->
            Recipient(value.number("member"), value.text("kind"), value.text("name"), value.text("token"), value.portrait())
        }
        change { Recipients.receive(request, choices); it }
    }
    "direct" -> {
        val request = event.getInt("request")
        val next = event.optJSONObject("destination")?.let { Destination(it.getLong("channel"), it.text("instance")) }
        change { Recipients.opened(request, next); it }
    }
    "forward" -> change { MediaFiles.forwarded(event.getInt("request"), event.getBoolean("success")); it }
    "management" -> {
        val key = event.getInt("request")
        val data = event.optJSONObject("data")
        change { AdminRequests.receive(key, data); it }
    }
    "admin_directory" -> change { state ->
        state.copy(directory = event.optJSONObject("directory").takeIf { state.account?.has(19) == true })
    }
    "channel_profile" -> change { state ->
        state.copy(profile = event.optJSONObject("channel").takeIf { state.account?.has(19) == true })
    }
    "topic_gone" -> {
        val d = event.getJSONObject("destination")
        val gone = Destination(d.getLong("channel"), d.text("instance"), d.getLong("topic"))
        change { state ->
            if (state.selection == gone) {
                val next = gone.copy(topic = null)
                val opened = Native.command("browse", "destination" to next.json())
                state.selecting(next.takeIf { opened }).copy(notice = "讨论已移除。", noticeOnPage = true)
            } else state
        }
    }
    "messages" -> {
        val page = event.optJSONObject("snapshot")?.let(::chat)
        val follow = page != null && event.optBoolean("follow")
        val reading = event.optJSONObject("reading")?.let {
            ReadingPosition(it.getLong("id"), it.getInt("offset"), it.getLong("latest"))
        }
        change { state ->
            if (page == null || page.destination == state.selection)
                state.copy(chat = page, messagePosition = if (follow) MessagePosition(null, null) else state.messagePosition.takeIf { page != null },
                    reading = if (state.chat == null || page == null || follow) reading else state.reading,
                    match = state.match.takeIf { page != null })
            else state
        }
    }
    "message_position" -> {
        val d = event.getJSONObject("destination")
        val destination = Destination(d.getLong("channel"), d.text("instance"), d.number("topic"))
        val position = MessagePosition(event.number("target"), event.number("origin"))
        change { state ->
            if (state.selection == destination && state.chat?.destination == destination)
                state.copy(messagePosition = position)
            else state
        }
    }
    "message_search" -> {
        val d = event.getJSONObject("destination")
        val destination = Destination(d.getLong("channel"), d.text("instance"), d.number("topic"))
        val item = event.getJSONObject("result")
        val result = MessageMatch(item.getInt("request"), item.getInt("index"), item.getInt("total"),
            item.number("selected"), item.getBoolean("jump"))
        change { state ->
            if (state.selection == destination && state.chat?.destination == destination)
                state.copy(match = result)
            else state
        }
    }
    "files" -> {
        val response = event.getJSONObject("event")
        val list = response.optJSONObject("page")?.let(FilePage::parse)
        change { ChannelFiles.receive(response, list); it }
    }
    "media" -> {
        val response = event.getJSONObject("event")
        if (response.getString("kind") == "ready") change {
            it.copy(media = response.optBoolean("enabled"))
        } else change {
            MediaFiles.receive(response)
            it
        }
    }
    "profile_result" -> change {
        it.copy(profileResult = event.getInt("request") to event.getBoolean("success"))
    }
    "submission" -> change {
        val receipt = event.text("nonce") to event.getBoolean("success")
        MediaFiles.submitted(receipt.first, receipt.second)
        it.copy(receipt = receipt)
    }
    "speaking" -> change { it.copy(speaking = event.ids("sessions").toSet()) }
    "audio" -> {
        val s = event.getJSONObject("state")
        change { it.copy(inputFailed = s.getBoolean("input_error"), outputFailed = s.getBoolean("output_error")) }
    }
    "release_changed" -> change { AppUpdates.announced(); it }
    "events" -> change { it.copy(live = event.getBoolean("online")) }
    "history" -> {
        val history = event.rows("items") { Connection(it.getLong("id"), it.getLong("at"), it.text("source"), it.text("ip"), it.text("region")) }
        val cursor = event.getLong("cursor")
        val more = event.getBoolean("more")
        val target = event.getLong("user_id")
        change { state ->
            if (state.historyTarget == target && (state.account?.id == target || state.account?.has(18) == true)
                && cursor == (state.history.lastOrNull()?.id ?: 0L)) {
                state.copy(history = state.history + history, moreHistory = more)
            } else state
        }
    }
    "devices" -> {
        val devices = event.rows("items") { Device(it.text("id"), it.text("platform") + " · " + it.text("app_version"),
            it.getBoolean("current"), it.getLong("expires_at")) }
        change { it.copy(devices = devices) }
    }
    "inventory" -> {
        val grants = event.rows("items") { Grant(it.getLong("grant_id"), it.getLong("cosmetic_id"), it.text("kind"), it.text("name"), it.decorationKey()?.takeIf { k -> k.revision > 0 },
            if (it.text("kind") == "title") it.emblem() else null) }
        change { it.copy(grants = grants, worn = event.ids("equipped")) }
    }
    "debug" -> {
        val enabled = event.getBoolean("enabled")
        val clear = event.getString("action") == "clear"
        val path = event.text("path")
        change { it.copy(debugEnabled = enabled, debugPath = path,
            debugExport = it.debugExport + if (path.isNotEmpty()) 1 else 0,
            notice = if (clear) "已清空本机诊断记录。" else it.notice, noticeOnPage = clear || it.noticeOnPage) }
    }
    "quality" -> {
        val q = event.getJSONObject("state")
        val ping = q.number("udp_rtt_ms") ?: q.number("tcp_rtt_ms")
        val playback = q.getJSONObject("playback")
        val text = "往返 " + (ping?.let { "$it ms" } ?: "—") +
            "   ·   丢包 " + q.getLong("uplink_lost") + "   ·   播放补偿 " + playback.getLong("concealed_ms") + " ms"
        val input = playback.getLong("input_callbacks")
        val output = playback.getLong("output_callbacks")
        change { it.copy(diagnostics = text, inputCallbacks = input, outputCallbacks = output) }
    }
    "failure", "notice", "admin_feedback" -> change {
        it.copy(notice = event.text("message"), noticeOnPage = event.text("type") == "notice" || event.optBoolean("success"))
    }
    else -> null
}
