package com.chaozj.rble

import android.graphics.BitmapFactory
import android.media.AudioManager
import android.media.MediaPlayer
import android.widget.MediaController
import android.widget.VideoView
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlin.math.abs

internal fun pictureBounds(view: IntSize, image: IntSize, scale: Float, pan: Offset): Rect {
    val factor = minOf(view.width.toFloat() / image.width, view.height.toFloat() / image.height) * scale
    val halfX = image.width * factor / 2
    val halfY = image.height * factor / 2
    val center = Offset(view.width * .5f, view.height * .5f) + pan
    return Rect(center.x - halfX, center.y - halfY, center.x + halfX, center.y + halfY)
}

private fun Offset.clamped(view: IntSize, pixels: IntSize, scale: Float): Offset {
    val bounds = pictureBounds(view, pixels, scale, Offset.Zero)
    val dx = (-bounds.left).coerceAtLeast(0f)
    val dy = (-bounds.top).coerceAtLeast(0f)
    return Offset(x.coerceIn(-dx, dx), y.coerceIn(-dy, dy))
}

@Composable
private fun ZoomPicture(path: String, close: () -> Unit, step: (Int) -> Unit) {
    val changePhoto by rememberUpdatedState(step)
    val bitmap by produceState<android.graphics.Bitmap?>(null, path) {
        value = withContext(Dispatchers.IO) { BitmapFactory.decodeFile(path) }
    }
    val image = bitmap ?: return
    var scale by remember(path) { mutableFloatStateOf(1f) }
    var pan by remember(path) { mutableStateOf(Offset.Zero) }
    val pixels = IntSize(image.width, image.height)
    Image(image.asImageBitmap(), "图片预览", contentScale = ContentScale.Fit,
        modifier = Modifier.fillMaxSize()
            .pointerInput(path) {
                // Observe without consuming. Pinch and zoomed panning own their whole gesture.
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                    if (scale > 1f) return@awaitEachGesture
                    while (true) {
                        val point = awaitPointerEvent(PointerEventPass.Initial).changes.singleOrNull()
                            ?: return@awaitEachGesture
                        if (point.pressed) continue
                        val delta = point.position - down.position
                        if (abs(delta.x) > 42.dp.toPx() && abs(delta.x) > abs(delta.y) * 1.4f) {
                            changePhoto(if (delta.x < 0f) 1 else -1)
                        }
                        break
                    }
                }
            }
            .pointerInput(path) {
                detectTapGestures(onTap = { point ->
                    if (point !in pictureBounds(size, pixels, scale, pan)) close()
                }, onDoubleTap = { point ->
                    if (point in pictureBounds(size, pixels, scale, pan)) {
                        scale = if (scale > 1f) 1f else 2.5f
                        pan = ((Offset(size.width * .5f, size.height * .5f) - point) * (scale - 1f))
                            .clamped(size, pixels, scale)
                    }
                })
            }
            .pointerInput(path) {
                detectTransformGestures { center, delta, zoom, _ ->
                    val next = (scale * zoom).coerceIn(1f, 6f)
                    val relative = center - Offset(size.width * .5f, size.height * .5f)
                    val moved = (pan - relative) * (next / scale) + relative + delta
                    scale = next
                    pan = moved.clamped(size, pixels, next)
                }
            }
            .graphicsLayer { scaleX = scale; scaleY = scale; translationX = pan.x; translationY = pan.y })
}

@Composable
private fun Clip(path: String, silent: Boolean) {
    val lifecycle by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    var player by remember(path) { mutableStateOf<MediaPlayer?>(null) }
    var error by remember(path) { mutableStateOf(false) }
    val muted by rememberUpdatedState(silent)
    val active by rememberUpdatedState(lifecycle == Lifecycle.State.RESUMED)
    if (error) { Small("本机无法播放此视频"); return }
    // Never request audio focus from the communication service.
    AndroidView(modifier = Modifier.fillMaxWidth(), factory = { context ->
        VideoView(context).apply {
            setAudioFocusRequest(AudioManager.AUDIOFOCUS_NONE)
            setMediaController(MediaController(context).also { it.setAnchorView(this) })
            setOnErrorListener { _, _, _ -> error = true; true }
            setOnPreparedListener {
                player = it
                val volume = if (muted) 0f else 1f
                it.setVolume(volume, volume)
                if (active) start()
            }
            setVideoPath(path)
        }
    }, onRelease = {
        it.setOnPreparedListener(null)
        it.stopPlayback()
        player = null
    }, update = { view ->
        val volume = if (silent) 0f else 1f
        player?.setVolume(volume, volume)
        if (lifecycle != Lifecycle.State.RESUMED && view.isPlaying) view.pause()
    })
}

@Composable
internal fun MediaViewer(state: CallState) {
    val id = MediaFiles.opening ?: return
    var share by remember(id) { mutableStateOf(false) }
    val close = { MediaFiles.close() }
    val path = MediaFiles.localPath
    val video = MediaFiles.video
    val message = MediaFiles.fromMessage
    val pins = MediaFiles.fromPins
    val rows = if (message == null || video) null else if (pins) state.chat?.pins else state.chat?.messages
    val album = remember(rows) {
        buildList<Pair<Long, Attachment>> {
            for (row in rows.orEmpty()) if (row.text != null) {
                for (file in row.files) if (file.kind == "image" && file.id != null && file.url == null) {
                    add(row.id to file)
                }
            }
        }
    }
    val position = album.indexOfFirst { it.first == message && it.second.id == id }
    if (message != null && !video && position < 0) {
        // The selected image has been withdrawn or is no longer visible.
        LaunchedEffect(id, message) { MediaFiles.close() }
        return
    }
    val canPage = album.size > 1 && position >= 0 && !share && MediaFiles.forwarding == null
    fun select(index: Int) {
        if (!canPage) return
        val (source, file) = album[index]
        MediaFiles.open(file, source, pins)
    }
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Column(Modifier.fillMaxSize().background(colors.surface).safeDrawingPadding()) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = close) { Glyph(R.drawable.ic_x, "关闭预览") }
                Text(if (video) "视频" else "图片", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                if (video && state.inCall) Glyph(R.drawable.ic_volume_x, "通话中视频静音", 18, colors.onSurfaceVariant)
                IconButton(enabled = path != null && MediaFiles.forwarding == null, onClick = { share = true }) {
                    Glyph(R.drawable.ic_forward, "转发")
                }
            }
            Box(Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.Center) {
                val progress = MediaFiles.progress
                when {
                    path != null && video -> key(path) { Clip(path, state.inCall || share) }
                    path != null -> key(id, message) {
                        ZoomPicture(path, close) { step ->
                            if (canPage) select((position + album.size + step) % album.size)
                        }
                    }
                    progress != null -> CircularProgressIndicator(progress = { progress })
                    else -> CircularProgressIndicator()
                }
            }
            if (position >= 0 && album.size > 1) {
                PhotoControls(position, album.size, Modifier.align(Alignment.CenterHorizontally).padding(vertical = 6.dp),
                    enabled = canPage, select = ::select)
            }
        }
        if (share) AlertDialog(onDismissRequest = { share = false }, title = { Text("转发到") }, text = {
            val places = state.places.orEmpty().filter { it.canForward && it.instance != state.selection?.instance }
            if (places.isEmpty()) Small("暂无其他可选会话")
            else LazyColumn(Modifier.heightIn(max = 400.dp)) {
                items(places, key = { it.instance }) { item ->
                    Row(Modifier.fillMaxWidth().testTag("forward-${item.id}").clickable(enabled = MediaFiles.forwarding == null) {
                        MediaFiles.forward(item)
                        share = false
                    }.padding(vertical = 14.dp), verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Glyph(if (item.direct) R.drawable.ic_user_round else R.drawable.ic_hash)
                        Text(item.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        }, confirmButton = { TextButton(onClick = { share = false }) { Text("取消") } })
    }
}
