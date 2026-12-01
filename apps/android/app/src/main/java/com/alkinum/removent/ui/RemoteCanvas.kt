package com.alkinum.removent.ui

import android.graphics.Bitmap
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import com.alkinum.removent.ui.theme.QuietColors
import kotlinx.coroutines.isActive
import org.json.JSONObject
import kotlin.math.min
import kotlin.math.roundToInt

@Composable
fun RemoteCanvas(
    model: ControllerViewModel,
    touchMode: TouchMode,
    modifier: Modifier = Modifier,
) {
    var bitmap by remember { mutableStateOf<Bitmap?>(null) }
    var imageBitmap by remember { mutableStateOf<androidx.compose.ui.graphics.ImageBitmap?>(null) }
    var frameTick by remember { mutableIntStateOf(0) }
    var canvasSize by remember { mutableStateOf(IntSize.Zero) }
    var zoomScale by remember(touchMode) { mutableFloatStateOf(1f) }
    var panOffset by remember(touchMode) { mutableStateOf(Offset.Zero) }
    var cursorNorm by remember { mutableStateOf(Offset(0.5f, 0.5f)) }

    LaunchedEffect(model.ready, model.sessionGeneration) {
        if (!model.ready) {
            bitmap = null
            imageBitmap = null
            return@LaunchedEffect
        }
        while (isActive && model.ready) {
            withFrameNanos {
                val prevFrames = model.receivedFrames
                val next = model.blitNextFrame(bitmap)
                if (next !== bitmap) {
                    bitmap = next
                    imageBitmap = next?.asImageBitmap()
                }
                if (model.receivedFrames != prevFrames) {
                    frameTick++
                }
            }
        }
    }

    val dstRect = remember(canvasSize, model.frameWidth, model.frameHeight, zoomScale, panOffset) {
        computeFittedRect(canvasSize, model.frameWidth, model.frameHeight, zoomScale, panOffset)
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(Color.Black)
            .onSizeChanged { canvasSize = it }
            .then(
                if (touchMode == TouchMode.TouchScreen) {
                    Modifier.nativeMultiTouchInput(model, dstRect)
                } else {
                    Modifier
                        .desktopZoomScrollInput(touchMode, dstRect, onZoomPan = { s, p ->
                            zoomScale = (zoomScale * s).coerceIn(1f, 4f)
                            panOffset = if (zoomScale <= 1.01f) Offset.Zero else panOffset + p
                        })
                        .desktopPointerTapAndDrag(
                            model = model,
                            touchMode = touchMode,
                            dstRect = dstRect,
                            cursorNorm = cursorNorm,
                            onCursorMove = { cursorNorm = it },
                        )
                },
            ),
    ) {
        Canvas(modifier = Modifier.fillMaxSize()) {
            // Read tick so Compose redraws on new frames without allocating objects.
            @Suppress("UNUSED_EXPRESSION")
            frameTick
            val img = imageBitmap ?: return@Canvas
            drawImage(
                image = img,
                dstOffset = IntOffset(dstRect.left.roundToInt(), dstRect.top.roundToInt()),
                dstSize = IntSize(dstRect.width.roundToInt().coerceAtLeast(1), dstRect.height.roundToInt().coerceAtLeast(1)),
            )
            if (touchMode == TouchMode.Trackpad && model.ready) {
                val cx = dstRect.left + cursorNorm.x * dstRect.width
                val cy = dstRect.top + cursorNorm.y * dstRect.height
                drawCircle(color = Color.Black.copy(alpha = 0.45f), radius = 8f, center = Offset(cx, cy))
                drawCircle(color = QuietColors.LightAccent, radius = 5.5f, center = Offset(cx, cy))
            }
        }
    }
}

private fun Modifier.nativeMultiTouchInput(
    model: ControllerViewModel,
    dstRect: Rect,
): Modifier = pointerInput(model, dstRect) {
    val activeSlots = LinkedHashMap<PointerId, Int>()
    awaitPointerEventScope {
        while (true) {
            val event = awaitPointerEvent()
            if (dstRect.width <= 0f || dstRect.height <= 0f) continue
            fun toNorm(pos: Offset): Pair<Int, Int> {
                val nx = ((pos.x - dstRect.left) / dstRect.width).coerceIn(0f, 1f)
                val ny = ((pos.y - dstRect.top) / dstRect.height).coerceIn(0f, 1f)
                return (nx * 65535f).roundToInt() to (ny * 65535f).roundToInt()
            }

            when (event.type) {
                PointerEventType.Press -> {
                    for (ch in event.changes) {
                        if (ch.pressed && !activeSlots.containsKey(ch.id) && activeSlots.size < 10) {
                            val used = activeSlots.values.toSet()
                            val slot = (0 until 10).firstOrNull { it !in used } ?: activeSlots.size
                            activeSlots[ch.id] = slot
                        }
                    }
                    val pts = event.changes.mapNotNull { ch ->
                        val slot = activeSlots[ch.id] ?: return@mapNotNull null
                        val (nx, ny) = toNorm(ch.position)
                        Triple(slot, nx, ny)
                    }
                    if (pts.isNotEmpty()) model.sendTouch("down", pts)
                    event.changes.forEach { it.consume() }
                }
                PointerEventType.Move -> {
                    val pts = event.changes.mapNotNull { ch ->
                        val slot = activeSlots[ch.id] ?: return@mapNotNull null
                        val (nx, ny) = toNorm(ch.position)
                        Triple(slot, nx, ny)
                    }
                    if (pts.isNotEmpty()) model.sendTouch("move", pts)
                    event.changes.forEach { it.consume() }
                }
                PointerEventType.Release -> {
                    val lifted = ArrayList<Triple<Int, Int, Int>>()
                    for (ch in event.changes) {
                        if (!ch.pressed) {
                            val slot = activeSlots.remove(ch.id) ?: continue
                            val (nx, ny) = toNorm(ch.position)
                            lifted.add(Triple(slot, nx, ny))
                        }
                    }
                    if (lifted.isNotEmpty()) model.sendTouch("up", lifted)
                    event.changes.forEach { it.consume() }
                }
                PointerEventType.Exit -> {
                    if (activeSlots.isNotEmpty()) {
                        val pts = activeSlots.values.map { Triple(it, 0, 0) }
                        activeSlots.clear()
                        model.sendTouch("cancel", pts)
                    }
                }
            }
        }
    }
}

private fun Modifier.desktopZoomScrollInput(
    touchMode: TouchMode,
    dstRect: Rect,
    onZoomPan: (Float, Offset) -> Unit,
): Modifier = pointerInput(touchMode, dstRect) {
    detectTransformGestures { _, pan, zoom, _ ->
        if (zoom != 1f || pan != Offset.Zero) {
            onZoomPan(zoom, pan)
        }
    }
}

private fun Modifier.desktopPointerTapAndDrag(
    model: ControllerViewModel,
    touchMode: TouchMode,
    dstRect: Rect,
    cursorNorm: Offset,
    onCursorMove: (Offset) -> Unit,
): Modifier = pointerInput(model, touchMode, dstRect, cursorNorm) {
    fun sendPointer(x: Float, y: Float, buttons: Int, action: String) {
        if (model.frameWidth <= 0 || model.frameHeight <= 0) return
        model.sendInput(
            JSONObject()
                .put("kind", "pointer")
                .put("width", model.frameWidth)
                .put("height", model.frameHeight)
                .put("x", x.toDouble())
                .put("y", y.toDouble())
                .put("buttons", buttons)
                .put("action", action),
        )
    }

    fun toFramePx(pos: Offset): Offset? {
        if (dstRect.width <= 0f || dstRect.height <= 0f || model.frameWidth <= 0) return null
        val nx = ((pos.x - dstRect.left) / dstRect.width).coerceIn(0f, 1f)
        val ny = ((pos.y - dstRect.top) / dstRect.height).coerceIn(0f, 1f)
        return Offset(nx * (model.frameWidth - 1), ny * (model.frameHeight - 1))
    }

    detectTapGestures(
        onTap = { pos ->
            val p = if (touchMode == TouchMode.Trackpad) {
                Offset(cursorNorm.x * (model.frameWidth - 1), cursorNorm.y * (model.frameHeight - 1))
            } else {
                toFramePx(pos) ?: return@detectTapGestures
            }
            sendPointer(p.x, p.y, 1, "LeftDown")
            sendPointer(p.x, p.y, 0, "LeftUp")
        },
        onDoubleTap = { pos ->
            val p = if (touchMode == TouchMode.Trackpad) {
                Offset(cursorNorm.x * (model.frameWidth - 1), cursorNorm.y * (model.frameHeight - 1))
            } else {
                toFramePx(pos) ?: return@detectTapGestures
            }
            sendPointer(p.x, p.y, 2, "RightDown")
            sendPointer(p.x, p.y, 0, "RightUp")
        },
    )
}.pointerInput(model, touchMode, dstRect, cursorNorm) {
    if (touchMode != TouchMode.Trackpad) return@pointerInput
    var cur = cursorNorm
    detectDragGestures { change, dragAmount ->
        change.consume()
        if (dstRect.width <= 0f || dstRect.height <= 0f || model.frameWidth <= 0) return@detectDragGestures
        cur = Offset(
            (cur.x + dragAmount.x / dstRect.width).coerceIn(0f, 1f),
            (cur.y + dragAmount.y / dstRect.height).coerceIn(0f, 1f),
        )
        onCursorMove(cur)
        model.sendInput(
            JSONObject()
                .put("kind", "pointer")
                .put("width", model.frameWidth)
                .put("height", model.frameHeight)
                .put("x", (cur.x * (model.frameWidth - 1)).toDouble())
                .put("y", (cur.y * (model.frameHeight - 1)).toDouble())
                .put("buttons", 0)
                .put("action", "Moved"),
        )
    }
}

private fun computeFittedRect(
    canvasSize: IntSize,
    frameW: Int,
    frameH: Int,
    zoom: Float,
    pan: Offset,
): Rect {
    if (canvasSize.width <= 0 || canvasSize.height <= 0 || frameW <= 0 || frameH <= 0) {
        return Rect(0f, 0f, canvasSize.width.toFloat(), canvasSize.height.toFloat())
    }
    val cw = canvasSize.width.toFloat()
    val ch = canvasSize.height.toFloat()
    val scale = min(cw / frameW.toFloat(), ch / frameH.toFloat()) * zoom
    val rw = frameW.toFloat() * scale
    val rh = frameH.toFloat() * scale
    val left = (cw - rw) / 2f + pan.x
    val top = (ch - rh) / 2f + pan.y
    return Rect(left, top, left + rw, top + rh)
}
