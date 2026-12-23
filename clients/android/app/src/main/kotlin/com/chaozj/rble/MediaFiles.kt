package com.chaozj.rble

import android.app.Application
import android.net.Uri
import androidx.compose.runtime.*
import java.io.File
import java.io.InputStream
import java.util.UUID
import kotlinx.coroutines.*
import org.json.JSONArray
import org.json.JSONObject

internal data class PictureKey(val kind: String, val id: Long) {
    fun json() = obj("kind" to kind, "id" to id)
}

internal data class Attachment(val kind: String, val id: Long?, val url: String?) {
    val video get() = kind == "video" || kind == "external_video"
    val picture get() = id?.takeIf { kind == "video" || kind == "image" }?.let { PictureKey(kind, it) }
    fun json() = obj("kind" to kind, "upload_id" to id, "url" to url)
    companion object {
        fun parse(value: JSONObject) = Attachment(value.getString("kind"),
            value.optLong("upload_id").takeIf { it > 0 }, value.optString("url").takeIf { it.isNotEmpty() })
    }
}

/** One editor per live visit. Survives navigation to the member list or
 * system picker. No private message or URI is saved in Activity state. */
internal class ChatEditor {
    val reply = mutableStateOf<Message?>(null)
    val edit = mutableStateOf<Message?>(null)
    val text = mutableStateOf("")
    val title = mutableStateOf("")
    val tags = mutableStateOf("")
    val writing = mutableStateOf(false)
    val pending = mutableStateOf<String?>(null)
    var parts by mutableStateOf<List<Attachment>>(emptyList())
        private set
    val unsaved get() = text.value.isNotEmpty() || title.value.isNotEmpty() || tags.value.isNotEmpty() ||
        parts.isNotEmpty() || pending.value != null || reply.value != null || edit.value != null || writing.value
    private var changed = false
    private val mentions = mutableMapOf<String, String>()

    private var autoMention: String? = null
    var mention by mutableStateOf<((Long, String) -> Unit)?>(null)

    fun quote(message: Message?, notify: Boolean = false) {
        autoMention?.let { text.value = text.value.removePrefix(it) }
        autoMention = null
        reply.value = message
        if (!notify || message == null || message.author <= 0 || message.author == Calls.current.account?.id) return
        val token = "@{member:${message.author}}"
        val label = bind(message.nickname, token)
        if (label in text.value || token in text.value) return
        val prefix = "$label "
        if (prefix.length + text.value.length <= 4000) {
            text.value = prefix + text.value
            autoMention = prefix
        }
    }

    fun bind(name: String, token: String): String {
        mentions.entries.firstOrNull { it.value == token }?.let { return it.key }
        val label = "@" + name.replace("\u2063", "")
        var alias = label + "\u2063"
        var index = 2
        while (alias in mentions) alias = label + "·" + index++ + "\u2063"
        mentions[alias] = token
        return alias
    }
    // Only explicitly selected recipients become stable references.
    fun wire(): String {
        var result = text.value
        for (label in mentions.keys.sortedByDescending { it.length }) result = result.replace(label, mentions.getValue(label))
        return result.replace("\u2063", "")
    }
    fun beginEdit(message: Message) {
        reset(message.files)
        edit.value = message
        reply.value = null
        var body = message.text.orEmpty()
        for (run in message.runs) {
            val token = run.mention ?: continue
            body = body.replace(token, bind(run.text.removePrefix("@"), token))
        }
        text.value = body
    }

    fun submitted(success: Boolean) {
        pending.value = null
        if (success) {
            text.value = ""
            autoMention = null
            mentions.clear()
            title.value = ""
            tags.value = ""
            writing.value = false
            edit.value = null
            reply.value = null
            parts = emptyList()
            changed = false
        }
    }

    fun add(part: Attachment) {
        if (part in parts || parts.size >= 4) { Calls.notice("附件重复或已达到 4 个。"); return }
        parts = parts + part
        changed = true
    }

    fun remove(part: Attachment) { parts = parts - part; changed = true }
    fun attach(body: JSONObject) { if (changed) body.put("attachments", JSONArray(parts.map { it.json() })) }
    fun reset(items: List<Attachment> = emptyList()) {
        if (MediaFiles.busy && !MediaFiles.avatar) MediaFiles.cancel()
        autoMention = null
        mentions.clear()
        parts = items
        changed = false
    }
}

internal enum class PictureUse(val wire: String, val label: String) {
    Avatar("avatar", "更换头像"), Cover("cover", "更换封面"), Channel("channel_icon", "上传频道图标")
}

internal object MediaFiles {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var appContext: Application
    private lateinit var home: File
    // Account-local metadata. Images stay in the bounded pixel cache.
    private val artwork = LinkedHashMap<DecorationKey, Decoration>(32, .75f, true)
    fun cachedDecoration(key: DecorationKey) = artwork[key]
    private val ornaments = mutableMapOf<DecorationKey, CompletableDeferred<Decoration?>>()
    private val previews = mutableMapOf<PictureKey, CompletableDeferred<String?>>()
    var fromMessage by mutableStateOf<Long?>(null)
        private set
    var fromPins by mutableStateOf(false)
        private set
    var opening by mutableStateOf<Long?>(null)
        private set
    var localPath by mutableStateOf<String?>(null)
        private set
    var video by mutableStateOf(false)
        private set
    var progress by mutableStateOf<Float?>(null)
        private set
    var forwarding by mutableStateOf<Int?>(null)
        private set
    private var task: Job? = null
    private var remaining: List<Uri> = emptyList()
    private var directory: File? = null
    private var request: String? = null
    var editor by mutableStateOf(ChatEditor())
        private set
    var busy by mutableStateOf(false)
        private set
    var picture by mutableStateOf<PictureUse?>(null)
        private set
    var crop by mutableStateOf<AvatarCrop?>(null)
        private set
    val avatar get() = picture != null
    private var iconUploaded: ((Long) -> Unit)? = null
    private var imported: ((JSONObject) -> Unit)? = null
    var importingArt by mutableStateOf(false)
        private set

    fun initialize(app: Application) {
        appContext = app
        home = File(app.cacheDir, "compose-media")
        val old = home.listFiles().orEmpty()
        scope.launch(Dispatchers.IO) { old.forEach { it.deleteRecursively() } }
    }
    private fun action(data: JSONObject) = Native.command("media", "action" to data)

    private fun finish() {
        remaining = emptyList()
        request = null
        busy = false
        picture = null
        crop = null
        iconUploaded = null
        importingArt = false
        imported = null
        task?.cancel()
        task = null
        directory?.let { dir -> scope.launch(Dispatchers.IO) { dir.deleteRecursively() } }
        directory = null
    }
    fun cancel() {
        request?.let { action(obj("kind" to "cancel", "request" to it)) }
        finish()
    }
    // Drafts only live in memory, bounded to 16 recently visited conversations.
    private val drafts = mutableStateListOf<Pair<Destination, ChatEditor>>()
    val hasDrafts get() = editor.unsaved || drafts.isNotEmpty()
    fun hasDraft(destination: Destination): Boolean {
        fun matches(place: Destination) = place.channel == destination.channel && place.instance == destination.instance &&
            (destination.topic == null || destination.topic == place.topic)
        return (Calls.current.selection?.let(::matches) == true && editor.unsaved) || drafts.any { matches(it.first) }
    }
    fun switch(old: Destination?, next: Destination?) {
        val restored = drafts.indexOfFirst { it.first == next }.takeIf { it >= 0 }?.let { drafts.removeAt(it).second }
        if (old != null && editor.unsaved) {
            drafts.add(old to editor)
            if (drafts.size > 16) drafts.removeAt(0)
        }
        clear(false)
        if (restored != null) editor = restored
    }
    fun restrict(places: List<Place>) {
        val visible = places.filter { it.mode != "voice_only" }.mapNotNull { it.destination }.toSet()
        drafts.removeAll { it.first.copy(topic = null) !in visible }
    }
    fun submitted(nonce: String, success: Boolean) {
        if (editor.pending.value == nonce) return editor.submitted(success)
        val index = drafts.indexOfFirst { it.second.pending.value == nonce }
        if (index >= 0) {
            if (success) drafts.removeAt(index) else drafts[index].second.submitted(false)
        }
    }
    var cacheBytes by mutableStateOf<Long?>(null)
        private set
    var checkingCache by mutableStateOf(false)
        private set
    fun mediaCache(clear: Boolean = false) {
        if (!checkingCache) {
            checkingCache = action(obj("kind" to "cache", "clear" to clear))
        }
    }
    fun clear(account: Boolean) {
        if (account) {
            drafts.clear()
            cacheBytes = null
            checkingCache = false
        }
        if (busy && (account || (!avatar && !importingArt))) {
            if (account) finish() else cancel()
        }
        editor = ChatEditor()
        previews.values.toList().forEach { it.complete(null) }
        previews.clear()
        if (account) {
            ornaments.values.toList().forEach { it.complete(null) }
            ornaments.clear()
            artwork.clear()
            ArtBitmaps.clear()
        }
        close(notify = !account)
    }
    fun clearAvatar() = clearPicture(PictureUse.Avatar)
    fun clearPicture(use: PictureUse) {
        if (busy || !Calls.current.canAvatar || use == PictureUse.Channel) return
        val nonce = UUID.randomUUID().toString()
        if (action(obj("kind" to use.wire, "request" to nonce))) {
            request = nonce
            busy = true
            picture = use
        }
    }
    // Keep only URI grants while queued. Each transfer rechecks the channel,
    // and finish() drops the queue on cancellation, draft change or failure.
    fun pick(uris: List<Uri>, use: PictureUse? = null, instance: String? = null, uploaded: ((Long) -> Unit)? = null) {
        val face = use != null
        if (busy || uris.isEmpty() || uris.any { it.scheme != "content" }) return
        if (uris.size > (if (face) 1 else 4 - editor.parts.size)) {
            Calls.notice("每条消息最多 4 个附件。")
            return
        }
        val uri = uris.first()
        val resolver = appContext.contentResolver
        val movie = runCatching { resolver.getType(uri)?.startsWith("video/") == true }.getOrDefault(false)
        val square = use == PictureUse.Avatar || use == PictureUse.Channel
        select(face, movie, use = use, instance = instance, uploaded = uploaded, cropAvatar = square) {
            resolver.openInputStream(uri)
        }
        if (busy) remaining = uris.drop(1)
    }
    fun select(face: Boolean, movie: Boolean, cosmetic: ((JSONObject) -> Unit)? = null,
        use: PictureUse? = if (face) PictureUse.Avatar else null, instance: String? = null,
        uploaded: ((Long) -> Unit)? = null, cropAvatar: Boolean = false, read: () -> InputStream?) {
        val current = Calls.current
        val page = current.chat
        fun authorized() = when (use) {
            PictureUse.Channel -> !instance.isNullOrBlank() && Calls.current.account?.has(19) == true
            PictureUse.Avatar, PictureUse.Cover -> Calls.current.canAvatar
            null -> true
        }
        if (busy || !current.media || !authorized() || face != (use != null) || (face && movie)) return
        if (cosmetic != null && (face || movie || current.account?.has(5) != true)) return
        if (!face && cosmetic == null && (page?.upload != true || !(page.send || page.forum && page.createTopic) || editor.pending.value != null || editor.parts.size == 4)) return
        val nonce = UUID.randomUUID().toString()
        request = nonce
        busy = true
        picture = use
        iconUploaded = uploaded
        imported = cosmetic
        importingArt = cosmetic != null
        task = scope.launch {
            val dir = File(home, nonce)
            var handedOff = false
            try {
                val transfer = withContext(Dispatchers.IO) {
                    check(dir.mkdirs())
                    requireNotNull(read()).use {
                        if (cosmetic == null) prepareMedia(appContext, dir, it, movie, if (cropAvatar) ::chooseCrop else null)
                        else obj("path" to copyPicked(it, File(dir, "art.image"), 32).absolutePath)
                    }
                }
                if (nonce != request || !authorized()) return@launch
                if (use == PictureUse.Channel) transfer.put("instance", instance)
                if (cosmetic != null && Calls.current.account?.has(5) != true) return@launch
                if (!face && cosmetic == null) {
                    if (Calls.current.chat?.destination != page?.destination || Calls.current.chat?.upload != true) return@launch
                    transfer.put("instance", page?.instance).put("channel", page?.channel).put("video", movie)
                }
                transfer.put("kind", if (cosmetic != null) "cosmetic" else use?.wire ?: "attach").put("request", nonce)
                handedOff = action(transfer)
                if (handedOff) directory = dir
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                if (nonce == request) Calls.notice(if (cosmetic == null) "无法处理文件。请选择照片或 256 MiB 以内的 MP4 视频。"
                    else "请选择 32 MiB 以内的 PNG、JPEG、WebP 或 .awebp。")
            } finally {
                if (!handedOff) {
                    if (request == nonce) finish()
                    withContext(NonCancellable + Dispatchers.IO) { dir.deleteRecursively() }
                }
            }
        }
    }
    private suspend fun chooseCrop(pending: AvatarCrop) = withContext(Dispatchers.Main.immediate) {
        crop = pending
        try { pending.result.await() }
        finally { if (crop === pending) crop = null }
    }

    suspend fun decoration(key: DecorationKey): Decoration? {
        if (!Calls.current.media) return null
        artwork[key]?.let { return it }
        val reply = ornaments[key] ?: run {
            if (!action(obj("kind" to "decoration", "key" to key.json()))) return null
            CompletableDeferred<Decoration?>().also { ornaments[key] = it }
        }
        return withTimeoutOrNull(30_000) { reply.await() }
    }
    suspend fun preview(key: PictureKey): String? {
        if (!Calls.current.media) return null
        val reply = previews[key] ?: run {
            if (!action(obj("kind" to "preview", "target" to key.json()))) return null
            CompletableDeferred<String?>().also { previews[key] = it }
        }
        return withTimeoutOrNull(30000) { reply.await() }
    }
    fun open(part: Attachment, message: Long? = null, pinned: Boolean = false) {
        if (forwarding != null) return
        if (part.url != null) {
            if (safeLink(part.url)) runCatching {
                appContext.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, Uri.parse(part.url))
                    .addCategory(android.content.Intent.CATEGORY_BROWSABLE).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
            }.onFailure { Calls.notice("无法打开链接") }
        } else if (part.id != null) {
            // A reused upload can occur in two consecutive messages.
            if (opening == part.id && !video && !part.video) {
                fromMessage = message
                fromPins = pinned
                return
            }
            close()
            if (action(obj("kind" to "open", "upload_id" to part.id))) {
                fromMessage = message
                fromPins = pinned
                opening = part.id
                video = part.video
            }
        }
    }

    fun close(notify: Boolean = true) {
        if (notify) opening?.let { action(obj("kind" to "close", "upload_id" to it)) }
        opening = null
        fromMessage = null
        fromPins = false
        localPath = null
        progress = null
        forwarding = null
    }

    fun forward(place: Place) {
        val id = opening ?: return
        val destination = place.destination ?: return
        if (localPath == null || forwarding != null || !place.canForward) return
        val ticket = kotlin.random.Random.nextInt(1, Int.MAX_VALUE)
        if (Native.command("forward", "request" to ticket, "destination" to destination.json(),
                "upload_id" to id, "video" to video)) forwarding = ticket
    }

    fun forwarded(ticket: Int, success: Boolean) {
        if (ticket != forwarding) return
        forwarding = null
        if (success) close()
    }
    fun receive(update: JSONObject) {
        when (update.optString("kind")) {
            "cache" -> {
                checkingCache = false
                cacheBytes = update.optLong("bytes", -1L).takeIf { it >= 0 }
            }
            "done" -> if (update.optString("request") == request) {
                if (picture == PictureUse.Channel && update.optBoolean("success") && Calls.current.account?.has(19) == true) {
                    update.number("icon_upload_id")?.takeIf { it > 0 }?.let { iconUploaded?.invoke(it) }
                } else if (importingArt && update.optBoolean("success") && Calls.current.account?.has(5) == true) {
                    update.optJSONObject("cosmetic")?.let { imported?.invoke(it) }
                } else if (update.optBoolean("success") && !avatar && !importingArt) {
                    update.optJSONObject("attachment")?.let {
                        editor.add(Attachment.parse(it))
                        val next = remaining
                        finish()
                        pick(next)
                        return
                    }
                }
                finish()
            }
            "loading" -> if (update.optLong("upload_id") == opening) {
                val state = update.optJSONObject("state") ?: return
                val total = state.optLong("total")
                if (total > 0) progress = (state.optLong("done").toFloat() / total).coerceIn(0f, 1f)
            }
            "open" -> if (update.optLong("upload_id") == opening) {
                val path = update.text("path")
                if (path.startsWith('/') && update.optBoolean("video") == video) localPath = path
                else close()
            }
            "decoration" -> {
                val key = update.optJSONObject("key")?.decorationKey() ?: return
                val reply = ornaments.remove(key) ?: return
                val skin = update.optJSONObject("artwork")?.let { runCatching { it.decoration() }.getOrNull() }
                if (skin != null) {
                    artwork[key] = skin
                    if (artwork.size > 256) artwork.remove(artwork.keys.first())
                }
                reply.complete(skin)
            }
            "preview" -> {
                val key = update.optJSONObject("target") ?: return
                val result = previews.remove(PictureKey(key.optString("kind"), key.optLong("id")))
                result?.complete(if (update.isNull("path")) null else update.optString("path"))
            }
        }
    }
}
