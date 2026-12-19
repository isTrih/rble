package com.chaozj.rble

import android.app.Application
import android.net.Uri
import android.provider.OpenableColumns
import androidx.compose.runtime.*
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import org.json.JSONObject

internal data class FileFolder(val key: String, val channel: Long, val name: String, val count: Int, val upload: Boolean)
internal data class SharedFile(val id: Long, val name: String, val uploader: String, val bytes: Long, val created: Long, val remove: Boolean)
internal data class FilePage(val folders: List<FileFolder>, val current: FileFolder?, val files: List<SharedFile>, val before: Long?) {
    companion object {
        private fun folder(v: JSONObject) = FileFolder(v.text("instance"), v.getLong("channel"), v.text("name"), v.getInt("count"), v.getBoolean("can_upload"))
        fun parse(v: JSONObject) = FilePage(v.rows("folders", ::folder), v.optJSONObject("current")?.let(::folder),
            v.rows("files") { f -> SharedFile(f.getLong("id"), f.text("name"), f.text("uploader"), f.getLong("bytes"),
                f.getLong("created_at"), f.getBoolean("can_delete")) }, v.number("before"))
    }
}

/** System document providers grant a URI, never a direct path. Only an opaque
 * cache file is shared with the Rust worker; display names stay metadata. */
internal object ChannelFiles {
    private lateinit var app: Application
    private lateinit var home: File
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var seq = 0
    private var reading by mutableStateOf<Int?>(null)
    private var working by mutableStateOf<Int?>(null)
    private var staging: File? = null
    private var copy: Job? = null
    private var operation by mutableStateOf("")
    var shown by mutableStateOf(false)
    var folder by mutableStateOf<String?>(null)
        private set
    var page by mutableStateOf<FilePage?>(null)
        private set
    var history by mutableStateOf(emptyList<Long>())
        private set
    var label by mutableStateOf("")
        private set
    var status by mutableStateOf("")
        private set
    var progress by mutableFloatStateOf(0f)
        private set
    val busy get() = working != null
    val loading get() = reading != null
    val saving get() = operation == "export"
    val canCancel get() = operation != "remove" && status != "正在确认"

    fun initialize(application: Application) {
        app = application
        home = File(app.cacheDir, "channel-files")
        val previous = home.listFiles().orEmpty()
        scope.launch(Dispatchers.IO) { previous.forEach { it.delete() } }
    }
    fun show(instance: String?) {
        shown = true
        folder = instance
        history = emptyList()
        refresh()
    }
    fun refresh() {
        val request = ++seq
        page = null
        reading = request.takeIf { send(it, obj("kind" to "list", "instance" to folder, "before" to history.lastOrNull())) }
    }
    fun more() { history = history + (page?.before ?: return); refresh() }
    fun previous() { history = history.dropLast(1); refresh() }
    private fun send(request: Int, data: JSONObject) = Native.command("files", "request" to request, "action" to data)
    private fun start(kind: String, name: String): Int {
        operation = kind
        label = name
        progress = 0f
        status = if (kind == "remove") "正在移除" else "准备文件"
        return (++seq).also { working = it }
    }
    private fun finish() {
        working = null
        status = ""
        label = ""
        operation = ""
        progress = 0f
        copy?.cancel()
        copy = null
        staging?.let { file -> scope.launch(Dispatchers.IO) { file.delete() } }
        staging = null
    }
    fun reset() {
        shown = false
        folder = null
        page = null
        history = emptyList()
        reading = null
        finish()
    }
    fun cancel() {
        val request = working ?: return
        if (copy != null || saving) finish() else send(request, obj("kind" to "cancel"))
    }

    private fun temporary() = File(home, UUID.randomUUID().toString()).also { staging = it }
    private suspend fun waitForAudio() {
        currentCoroutineContext().ensureActive()
        if (Calls.current.inCall) {
            withContext(Dispatchers.Main) { status = "语音中，已暂停" }
            Calls.flow.first { !it.inCall }
            withContext(Dispatchers.Main) { status = "准备文件" }
        }
    }

    // Keep document provider I/O off the UI thread. A provider may itself be
    // remote, so check call state before opening it and between bounded reads.
    private suspend fun stream(input: InputStream, output: OutputStream) {
        val buffer = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            waitForAudio()
            val length = input.read(buffer)
            if (length < 0) break
            total += length
            require(total <= 256L * 1024 * 1024)
            output.write(buffer, 0, length)
        }
        require(total > 0)
    }

    fun upload(uri: Uri, instance: String) {
        if (busy || uri.scheme != "content" || instance != folder || page?.current?.upload != true) return
        val request = start("upload", "正在读取文件")
        val tmp = temporary()
        copy = scope.launch {
            try {
                val name = withContext(Dispatchers.IO) {
                    waitForAudio()
                    val resolver = app.contentResolver
                    val display = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use {
                        check(it.moveToFirst())
                        val column = it.getColumnIndex(OpenableColumns.SIZE)
                        if (column >= 0 && !it.isNull(column)) require(it.getLong(column) <= 256L * 1024 * 1024)
                        it.getString(it.getColumnIndexOrThrow(OpenableColumns.DISPLAY_NAME))
                    } ?: error("missing name")
                    require(display.isNotBlank() && display.length <= 240)
                    home.mkdirs()
                    resolver.openInputStream(uri)!!.use { input -> tmp.outputStream().use { stream(input, it) } }
                    display
                }
                if (working != request) return@launch
                copy = null
                label = name
                if (!send(request, obj("kind" to "upload", "instance" to instance, "name" to name, "path" to tmp.path))) finish()
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) {
                if (working == request) { Calls.notice("文件无法读取，请选择 1 字节至 256 MiB 的文件。"); finish() }
            }
        }
    }

    fun select(item: SharedFile, remove: Boolean = false) {
        val key = folder ?: return
        if (busy || page?.files?.contains(item) != true || remove && !item.remove) return
        val kind = if (remove) "remove" else "download"
        val id = start(kind, item.name)
        val payload = obj("kind" to kind, "instance" to key, "id" to item.id)
        if (!remove) {
            home.mkdirs()
            payload.put("path", temporary().path)
        }
        if (!send(id, payload)) finish()
    }

    fun save(uri: Uri?, request: Int) {
        val file = staging ?: return
        if (!saving || working != request) return
        if (uri?.scheme != "content") { finish(); return }
        operation = "saving"
        status = "正在保存"
        copy = scope.launch {
            try {
                withContext(Dispatchers.IO) {
                    waitForAudio()
                    file.inputStream().use { input ->
                        app.contentResolver.openOutputStream(uri, "wt")!!.use { stream(input, it) }
                    }
                }
                Calls.notice("文件已保存。")
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) { Calls.notice("保存失败，请检查存储空间与访问权限。") }
            finally { if (working == request) finish() }
        }
    }
    val saveRequest get() = working?.takeIf { saving && status == "选择保存位置" }
    fun receive(event: JSONObject, list: FilePage?) {
        val request = event.optInt("request")
        when (event.text("kind")) {
            "changed" -> if (shown && !loading && !busy && (folder == null || page?.current?.channel == event.number("channel"))) refresh()
            "listed" -> if (reading == request) {
                page = list
                reading = null
            }
            "progress" -> if (working == request) {
                progress = (event.optLong("done").toFloat() / event.optLong("total").coerceAtLeast(1)).coerceIn(0f, 1f)
                status = when (event.text("phase")) {
                    "paused" -> "语音中，已暂停"
                    "transferring" -> "传输中 ${(progress * 100).toInt()}%"
                    "confirming" -> "正在确认"
                    else -> "准备文件"
                }
            }
            "finished" -> if (working == request) {
                if (event.optBoolean("success")) {
                    if (operation == "download") {
                        operation = "export"
                        status = "选择保存位置"
                        if (!shown) Calls.notice("文件已下载，打开服务器文件选择保存位置。")
                        return
                    }
                    Calls.notice(if (operation == "upload") "文件已上传。" else "文件已移除。")
                    if (shown) { history = emptyList(); refresh() }
                }
                finish()
            }
        }
    }
}
