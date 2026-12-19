package com.chaozj.rble

import org.json.JSONObject

internal data class AudioOptions(
    val muted: Boolean = true, val deaf: Boolean = false, val ptt: Boolean = false,
    val denoise: Boolean = true, val echo: Boolean = true,
) {
    fun json(): JSONObject = obj("muted" to muted, "deaf" to deaf, "push_to_talk" to ptt,
        "noise_suppression" to denoise, "echo_cancellation" to echo)
}

internal data class Account(val id: Long, val name: String, val nickname: String, val bio: String, val level: Int, val avatar: Long? = null)
internal data class Lane(val id: Long?, val name: String, val avatar: String, val depth: Int, val canEnter: Boolean, val voiceOnly: Boolean)
internal data class Member(
    val session: Long, val user: Long?, val channel: Long, val display: String,
    val location: String, val muted: Boolean, val volume: Int, val title: String, val avatar: Long? = null,
)
internal data class Room(
    val channel: Long, val session: Long, val udp: Boolean,
    val lanes: List<Lane>, val members: List<Member>,
) {
    val current = lanes.firstOrNull { it.id == channel }
    val title = current?.name ?: "频道 #$channel"
    val people = members.filter { it.channel == channel }
}
internal data class Run(
    val text: String, val bold: Boolean, val italic: Boolean, val strike: Boolean,
    val code: Boolean, val quote: Boolean, val url: String,
)
internal data class Card(val title: String, val icon: String, val fields: List<Pair<String, String>>, val url: String)
internal data class Message(
    val id: Long, val author: Long, val nickname: String, val at: Long, val edited: Boolean,
    val pinned: Boolean, val text: String?, val runs: List<Run>, val quote: String?, val card: Card?,
    val avatar: Long? = null, val files: List<Attachment> = emptyList(),
)
internal data class Chat(
    val channel: Long, val instance: String, val announcement: String, val description: String,
    val send: Boolean, val pin: Boolean, val moderate: Boolean, val older: Boolean,
    val pins: List<Message>, val messages: List<Message>, val upload: Boolean = false,
)
internal data class Device(val id: String, val name: String, val current: Boolean, val expires: Long)
internal data class Grant(val id: Long, val kind: String, val name: String)
internal data class Connection(val time: Long, val source: String, val ip: String, val region: String)

internal data class CallState(
    val host: String = "chat.trih.top", val ready: Boolean = false, val busy: Boolean = false,
    val resume: Boolean = false, val account: Account? = null,
    val phase: String = "offline", val room: Room? = null, val joinedAt: Long = 0,
    val speaking: Set<Long> = emptySet(), val audio: AudioOptions = AudioOptions(),
    val inputFailed: Boolean = false, val outputFailed: Boolean = false, val live: Boolean = false,
    val chat: Chat? = null, val receipt: Pair<String, Boolean>? = null,
    val devices: List<Device> = emptyList(), val history: List<Connection> = emptyList(),
    val grants: List<Grant> = emptyList(), val worn: List<Long> = emptyList(),
    val diagnostics: String = "", val notice: String = "",
    val inputCallbacks: Long = 0, val outputCallbacks: Long = 0,
    val media: Boolean = false, val canAvatar: Boolean = false,
) {
    val inCall get() = phase != "offline"
    val phaseText get() = when (phase) {
        "connecting" -> "正在连接"
        "reconnecting" -> "正在重连"
        "connected" -> if (room?.udp == true) "UDP" else "TCP"
        else -> "未连接"
    }
}

internal fun CallState.voice(phase: String, room: Room?, at: Long): CallState {
    if (phase == "offline") return copy(phase = phase, room = null, joinedAt = 0, chat = null,
        inputFailed = false, outputFailed = false, speaking = emptySet(), diagnostics = "")
    if (room == null) return copy(phase = phase, chat = null, speaking = emptySet())
    val same = room.channel == this.room?.channel && joinedAt > 0
    return copy(phase = phase, room = room, joinedAt = if (same) joinedAt else at,
        chat = chat?.takeIf { it.channel == room.channel },
        speaking = if (same && room.session == this.room.session) speaking else emptySet())
}

internal fun obj(vararg fields: Pair<String, Any?>) =
    JSONObject().apply { fields.forEach { (key, value) -> put(key, value) } }
private fun JSONObject.text(key: String) = if (isNull(key)) "" else getString(key)
private fun JSONObject.number(key: String) = if (isNull(key)) null else getLong(key)
private fun JSONObject.ids(key: String) = optJSONArray(key)?.let { a -> List(a.length()) { a.getLong(it) } }.orEmpty()
private fun <T> JSONObject.rows(key: String, map: (JSONObject) -> T): List<T> =
    optJSONArray(key)?.let { a -> List(a.length()) { map(a.getJSONObject(it)) } }.orEmpty()

private fun room(r: JSONObject) = Room(
    r.getLong("current"), r.getLong("session"), r.getBoolean("udp"),
    r.rows("navigation") { lane -> Lane(lane.number("id"), lane.getString("name"), lane.text("avatar"),
        lane.getInt("depth"), lane.getBoolean("can_enter"), lane.getBoolean("voice_only")) },
    r.rows("members") { peer ->
        val title = peer.optJSONObject("equipment")?.optJSONArray("title")?.optJSONObject(0)?.text("label").orEmpty()
        Member(peer.getLong("session"), peer.number("user_id"), peer.getLong("channel"), peer.getString("display"),
            peer.text("flag") + peer.text("region"), peer.getBoolean("muted") || peer.getBoolean("self_muted")
                || peer.getBoolean("suppressed"), peer.getInt("volume"), title, peer.number("avatar_asset_id"))
    },
)

private fun message(item: JSONObject): Message {
    val content = item.optJSONObject("content")
    val quote = item.optJSONObject("quote")?.let { it.text("nickname") + " · " + it.text("summary").ifEmpty { "消息已撤回" } }
    val card = content?.optJSONObject("card")?.let { c ->
        Card(c.text("title"), c.text("icon"), c.rows("fields") { it.text("label") to it.text("value") }, c.text("url"))
    }
    val runs = content?.rows("runs") { r -> Run(r.text("text"), r.optBoolean("bold"),
        r.optBoolean("italic"), r.optBoolean("strike"), r.optBoolean("code"), r.optBoolean("quote"), r.text("url")) }.orEmpty()
    return Message(item.getLong("id"), item.getLong("author"), item.text("nickname"), item.getLong("created_at"),
        !item.isNull("edited_at"), item.getBoolean("pinned"), content?.text("text"), runs, quote, card,
        item.number("avatar_asset_id"), content?.rows("attachments", Attachment::parse).orEmpty())
}

private fun chat(s: JSONObject): Chat {
    val channel = s.getJSONObject("channel")
    val profile = channel.getJSONObject("profile")
    val access = s.getJSONObject("access")
    return Chat(channel.getLong("id"), channel.getString("instance"), profile.text("announcement"), profile.text("description"),
        access.getBoolean("send"), access.getBoolean("pin"), access.getBoolean("moderate"), !s.isNull("before"),
        s.rows("pins", ::message), s.rows("messages", ::message), access.optBoolean("upload"))
}

internal typealias Change = (CallState) -> CallState
private fun change(block: Change) = block

/** Keep message decoding off both the main and the audio threads. Apply only
 * immutable projections on main, in order, without polling the Rust worker. */
internal fun decodeUpdate(event: JSONObject): Change? = when (event.getString("type")) {
    "ready" -> change { it.copy(host = event.getString("host"), ready = true, resume = event.getBoolean("resumable")) }
    "busy" -> change { it.copy(busy = event.getBoolean("active")) }
    "account" -> {
        val u = event.getJSONObject("user")
        val user = Account(u.getLong("id"), u.text("username"), u.text("nickname"), u.text("bio"), u.getInt("level"), u.number("avatar_asset_id"))
        change { it.copy(account = user) }
    }
    "signed_out" -> change { CallState(host = it.host, ready = true) }
    "preferences" -> {
        val o = event.getJSONObject("options")
        val audio = AudioOptions(o.getBoolean("muted"), o.getBoolean("deaf"), o.getBoolean("push_to_talk"),
            o.getBoolean("noise_suppression"), o.getBoolean("echo_cancellation"))
        change { it.copy(audio = audio) }
    }
    "voice" -> {
        val phase = event.getString("phase")
        val room = event.optJSONObject("room")?.let(::room)
        val at = System.currentTimeMillis()
        change { it.voice(phase, room, at) }
    }
    "messages" -> {
        val page = event.optJSONObject("snapshot")?.let(::chat)
        change { state -> state.copy(chat = page?.takeIf { it.channel == state.room?.channel }) }
    }
    "media" -> {
        val response = event.getJSONObject("event")
        if (response.getString("kind") == "ready") change {
            it.copy(media = response.optBoolean("enabled"), canAvatar = response.optBoolean("can_avatar"))
        } else change {
            MediaFiles.receive(response)
            it
        }
    }
    "submission" -> change { it.copy(receipt = event.text("nonce") to event.getBoolean("success")) }
    "speaking" -> change { it.copy(speaking = event.ids("sessions").toSet()) }
    "audio" -> {
        val s = event.getJSONObject("state")
        change { it.copy(inputFailed = s.getBoolean("input_error"), outputFailed = s.getBoolean("output_error")) }
    }
    "events" -> change { it.copy(live = event.getBoolean("online")) }
    "history" -> {
        val history = event.rows("items") { Connection(it.getLong("at"), it.text("source"), it.text("ip"), it.text("region")) }
        change { it.copy(history = history) }
    }
    "devices" -> {
        val devices = event.rows("items") { Device(it.text("id"), it.text("platform") + " · " + it.text("app_version"),
            it.getBoolean("current"), it.getLong("expires_at")) }
        change { it.copy(devices = devices) }
    }
    "inventory" -> {
        val grants = event.rows("items") { Grant(it.getLong("grant_id"), it.text("kind"), it.text("name")) }
        change { it.copy(grants = grants, worn = event.ids("equipped")) }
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
    "failure", "notice" -> change { it.copy(notice = event.text("message")) }
    else -> null
}
