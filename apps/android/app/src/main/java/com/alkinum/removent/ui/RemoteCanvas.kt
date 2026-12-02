package com.alkinum.removent.ui

import android.graphics.Bitmap
import android.os.SystemClock
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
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
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.AwaitPointerEventScope
import androidx.compose.ui.input.pointer.PointerEvent
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.PointerType
import androidx.compose.ui.input.pointer.isPrimaryPressed
import androidx.compose.ui.input.pointer.isSecondaryPressed
import androidx.compose.ui.input.pointer.isTertiaryPressed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import com.alkinum.removent.ui.theme.LocalQuietTokens
import kotlinx.coroutines.isActive
import org.json.JSONObject
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.min
import kotlin.math.roundToInt

object RemoteCanvasMath {
    fun computeFittedRect(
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

    fun clampPan(pan: Offset, canvasSize: IntSize, frameW: Int, frameH: Int, zoom: Float): Offset {
        if (zoom <= 1.01f || canvasSize.width <= 0 || canvasSize.height <= 0 || frameW <= 0 || frameH <= 0) {
            return Offset.Zero
        }
        val cw = canvasSize.width.toFloat()
        val ch = canvasSize.height.toFloat()
        val baseScale = min(cw / frameW.toFloat(), ch / frameH.toFloat())
        val scaledW = frameW * baseScale * zoom
        val scaledH = frameH * baseScale * zoom
        val maxPanX = maxOf(0f, (scaledW - cw) / 2f + cw * 0.15f)
        val maxPanY = maxOf(0f, (scaledH - ch) / 2f + ch * 0.15f)
        return Offset(pan.x.coerceIn(-maxPanX, maxPanX), pan.y.coerceIn(-maxPanY, maxPanY))
    }

    fun uncoveredTypingArea(canvasSize: IntSize, keyboardHeightPx: Float): Rect {
        val cw = canvasSize.width.toFloat().coerceAtLeast(1f)
        val ch = canvasSize.height.toFloat().coerceAtLeast(1f)
        val visibleH = (ch - keyboardHeightPx).coerceAtLeast(ch * 0.2f)
        return Rect(0f, 0f, cw, visibleH)
    }
}

@Composable
fun RemoteCanvas(
    model: ControllerViewModel,
    touchMode: TouchMode,
    fitRequest: Int,
    keyboardVisible: Boolean,
    imeBottomInsetPx: Float,
    onUserActivity: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tokens = LocalQuietTokens.current
    val haptic = LocalHapticFeedback.current
    var bitmap by remember { mutableStateOf<Bitmap?>(null) }
    var imageBitmap by remember { mutableStateOf<ImageBitmap?>(null) }
    var frameTick by remember { mutableIntStateOf(0) }
    var canvasSize by remember { mutableStateOf(IntSize.Zero) }
    var zoomScale by remember(touchMode) { mutableFloatStateOf(1f) }
    var panOffset by remember(touchMode) { mutableStateOf(Offset.Zero) }
    var cursorNorm by remember { mutableStateOf(Offset(0.5f, 0.5f)) }
    var lastClickNorm by remember { mutableStateOf(Offset(0.5f, 0.5f)) }

    LaunchedEffect(fitRequest) {
        if (fitRequest > 0) {
            zoomScale = 1f
            panOffset = Offset.Zero
        }
    }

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

    val typingShiftY = remember(keyboardVisible, imeBottomInsetPx, canvasSize, model.frameWidth, model.frameHeight, zoomScale, panOffset, lastClickNorm) {
        if (!keyboardVisible || imeBottomInsetPx <= 0f || canvasSize.height <= 0 || model.frameHeight <= 0) {
            0f
        } else {
            val baseRect = RemoteCanvasMath.computeFittedRect(canvasSize, model.frameWidth, model.frameHeight, zoomScale, panOffset)
            val safeArea = RemoteCanvasMath.uncoveredTypingArea(canvasSize, imeBottomInsetPx)
            val targetY = baseRect.top + lastClickNorm.y * baseRect.height
            val margin = 48f
            if (targetY > safeArea.bottom - margin) {
                (safeArea.bottom - margin) - targetY
            } else {
                0f
            }
        }
    }

    val dstRect = remember(canvasSize, model.frameWidth, model.frameHeight, zoomScale, panOffset, typingShiftY) {
        RemoteCanvasMath.computeFittedRect(
            canvasSize = canvasSize,
            frameW = model.frameWidth,
            frameH = model.frameHeight,
            zoom = zoomScale,
            pan = panOffset + Offset(0f, typingShiftY),
        )
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(Color.Black)
            .onSizeChanged { canvasSize = it }
            .then(
                if (touchMode == TouchMode.TouchScreen) {
                    Modifier.nativeMultiTouchInput(model, dstRect, onUserActivity)
                } else {
                    Modifier.desktopUnifiedInput(
                        model = model,
                        touchMode = touchMode,
                        canvasSize = canvasSize,
                        dstRect = dstRect,
                        getZoom = { zoomScale },
                        getPan = { panOffset },
                        onZoomPan = { z, p ->
                            zoomScale = z.coerceIn(1f, 4f)
                            panOffset = RemoteCanvasMath.clampPan(p, canvasSize, model.frameWidth, model.frameHeight, zoomScale)
                        },
                        getCursorNorm = { cursorNorm },
                        onCursorMove = { cursorNorm = it },
                        onLastClickNorm = { lastClickNorm = it },
                        onLongPressHaptic = { haptic.performHapticFeedback(HapticFeedbackType.LongPress) },
                        onUserActivity = onUserActivity,
                    )
                },
            ),
    ) {
        Canvas(modifier = Modifier.fillMaxSize()) {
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
                drawCircle(color = Color.Black.copy(alpha = 0.5f), radius = 9f, center = Offset(cx, cy))
                drawCircle(color = tokens.accent, radius = 6f, center = Offset(cx, cy))
            }
        }
    }
}

private fun Modifier.nativeMultiTouchInput(
    model: ControllerViewModel,
    dstRect: Rect,
    onUserActivity: () -> Unit,
): Modifier = pointerInput(model, dstRect) {
    val activeSlots = LinkedHashMap<PointerId, Int>()
    awaitPointerEventScope {
        while (true) {
            val event = awaitPointerEvent()
            onUserActivity()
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

private fun Modifier.desktopUnifiedInput(
    model: ControllerViewModel,
    touchMode: TouchMode,
    canvasSize: IntSize,
    dstRect: Rect,
    getZoom: () -> Float,
    getPan: () -> Offset,
    onZoomPan: (Float, Offset) -> Unit,
    getCursorNorm: () -> Offset,
    onCursorMove: (Offset) -> Unit,
    onLastClickNorm: (Offset) -> Unit,
    onLongPressHaptic: () -> Unit,
    onUserActivity: () -> Unit,
): Modifier = pointerInput(model, touchMode, canvasSize, dstRect) {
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

    fun sendScroll(dx: Float, dy: Float, phase: String) {
        model.sendInput(
            JSONObject()
                .put("kind", "scroll")
                .put("dx", dx.toDouble())
                .put("dy", dy.toDouble())
                .put("phase", phase),
        )
    }

    fun toNorm(pos: Offset): Offset {
        if (dstRect.width <= 0f || dstRect.height <= 0f) return Offset(0.5f, 0.5f)
        return Offset(
            ((pos.x - dstRect.left) / dstRect.width).coerceIn(0f, 1f),
            ((pos.y - dstRect.top) / dstRect.height).coerceIn(0f, 1f),
        )
    }

    fun normToFramePx(norm: Offset): Offset {
        val w = (model.frameWidth - 1).coerceAtLeast(1)
        val h = (model.frameHeight - 1).coerceAtLeast(1)
        return Offset(norm.x * w, norm.y * h)
    }

    awaitPointerEventScope {
        var mouseButtons = 0
        while (true) {
            val first = awaitPointerEvent()
            onUserActivity()
            if (first.changes.any { it.type == PointerType.Mouse }) {
                handleMouseEvent(first, ::toNorm, ::normToFramePx, ::sendPointer, ::sendScroll, onCursorMove, onLastClickNorm, mouseButtons) {
                    mouseButtons = it
                }
                continue
            }
            if (first.type != PointerEventType.Press) continue
            runTouchGestureSession(
                initial = first,
                touchMode = touchMode,
                dstRect = dstRect,
                getZoom = getZoom,
                getPan = getPan,
                onZoomPan = onZoomPan,
                getCursorNorm = getCursorNorm,
                onCursorMove = onCursorMove,
                onLastClickNorm = onLastClickNorm,
                toNorm = ::toNorm,
                normToFramePx = ::normToFramePx,
                sendPointer = ::sendPointer,
                sendScroll = ::sendScroll,
                onLongPressHaptic = onLongPressHaptic,
            )
        }
    }
}

private fun handleMouseEvent(
    event: PointerEvent,
    toNorm: (Offset) -> Offset,
    normToFramePx: (Offset) -> Offset,
    sendPointer: (Float, Float, Int, String) -> Unit,
    sendScroll: (Float, Float, String) -> Unit,
    onCursorMove: (Offset) -> Unit,
    onLastClickNorm: (Offset) -> Unit,
    prevButtons: Int,
    setButtons: (Int) -> Unit,
) {
    val ch = event.changes.firstOrNull() ?: return
    val norm = toNorm(ch.position)
    val px = normToFramePx(norm)
    onCursorMove(norm)

    if (event.type == PointerEventType.Scroll) {
        val d = ch.scrollDelta
        sendScroll(-d.x * 12f, -d.y * 12f, "changed")
        ch.consume()
        return
    }
    var mask = 0
    if (event.buttons.isPrimaryPressed) mask = mask or 1
    if (event.buttons.isSecondaryPressed) mask = mask or 2
    if (event.buttons.isTertiaryPressed) mask = mask or 4
    setButtons(mask)

    when (event.type) {
        PointerEventType.Press -> {
            onLastClickNorm(norm)
            val action = when {
                (mask and 2) != 0 && (prevButtons and 2) == 0 -> "RightDown"
                (mask and 4) != 0 && (prevButtons and 4) == 0 -> "OtherDown"
                else -> "LeftDown"
            }
            sendPointer(px.x, px.y, mask, action)
        }
        PointerEventType.Release -> {
            val action = when {
                (prevButtons and 2) != 0 && (mask and 2) == 0 -> "RightUp"
                (prevButtons and 4) != 0 && (mask and 4) == 0 -> "OtherUp"
                else -> "LeftUp"
            }
            sendPointer(px.x, px.y, mask, action)
        }
        PointerEventType.Move -> {
            val action = if ((mask and 1) != 0) "LeftDragged" else "Moved"
            sendPointer(px.x, px.y, mask, action)
        }
    }
    ch.consume()
}

private suspend fun AwaitPointerEventScope.runTouchGestureSession(
    initial: PointerEvent,
    touchMode: TouchMode,
    dstRect: Rect,
    getZoom: () -> Float,
    getPan: () -> Offset,
    onZoomPan: (Float, Offset) -> Unit,
    getCursorNorm: () -> Offset,
    onCursorMove: (Offset) -> Unit,
    onLastClickNorm: (Offset) -> Unit,
    toNorm: (Offset) -> Offset,
    normToFramePx: (Offset) -> Offset,
    sendPointer: (Float, Float, Int, String) -> Unit,
    sendScroll: (Float, Float, String) -> Unit,
    onLongPressHaptic: () -> Unit,
) {
    val startMs = SystemClock.uptimeMillis()
    val firstPos = initial.changes.first().position
    var maxPointers = initial.changes.count { it.pressed }
    var totalTravel = 0f
    var dragging = false
    var scrolling = false
    var zooming = false
    var panning = false
    var dragCursor = if (touchMode == TouchMode.Trackpad) getCursorNorm() else toNorm(firstPos)
    var twoFingerCentroid = firstPos

    initial.changes.forEach { it.consume() }

    while (true) {
        val timeout = if (!dragging && !scrolling && !zooming && !panning && maxPointers == 1) {
            (350L - (SystemClock.uptimeMillis() - startMs)).coerceAtLeast(1L)
        } else {
            Long.MAX_VALUE
        }
        val ev = if (timeout < Long.MAX_VALUE) withTimeoutOrNull(timeout) { awaitPointerEvent() } else awaitPointerEvent()
        if (ev == null) {
            if (maxPointers == 1 && totalTravel < 18f) {
                dragging = true
                onLongPressHaptic()
                val px = normToFramePx(dragCursor)
                sendPointer(px.x, px.y, 1, "LeftDown")
            }
            continue
        }

        val pressed = ev.changes.filter { it.pressed }
        if (pressed.size > maxPointers) maxPointers = pressed.size

        if (pressed.isEmpty()) {
            val elapsed = SystemClock.uptimeMillis() - startMs
            if (dragging) {
                val px = normToFramePx(dragCursor)
                sendPointer(px.x, px.y, 0, "LeftUp")
            } else if (scrolling) {
                sendScroll(0f, 0f, "ended")
            } else if (!zooming && !panning && elapsed < 350L && totalTravel < 22f) {
                val targetNorm = if (touchMode == TouchMode.Trackpad) getCursorNorm() else toNorm(firstPos)
                onLastClickNorm(targetNorm)
                val px = normToFramePx(targetNorm)
                if (maxPointers >= 2) {
                    sendPointer(px.x, px.y, 2, "RightDown")
                    sendPointer(px.x, px.y, 0, "RightUp")
                } else {
                    sendPointer(px.x, px.y, 1, "LeftDown")
                    sendPointer(px.x, px.y, 0, "LeftUp")
                }
            }
            ev.changes.forEach { it.consume() }
            break
        }

        when {
            pressed.size >= 3 -> {
                val pan = ev.calculatePan()
                if (pan != Offset.Zero) {
                    panning = true
                    onZoomPan(getZoom(), getPan() + pan)
                }
            }
            pressed.size == 2 -> {
                val zoom = ev.calculateZoom()
                val pan = ev.calculatePan()
                val centroid = ev.calculateCentroid(useCurrent = true)
                totalTravel += hypot(pan.x, pan.y)
                if (!scrolling && (zooming || abs(zoom - 1f) > 0.035f)) {
                    zooming = true
                    val prevZ = getZoom()
                    val nextZ = (prevZ * zoom).coerceIn(1f, 4f)
                    val factor = nextZ / prevZ
                    val nextPan = (getPan() * factor) + pan + (centroid - Offset(dstRect.center.x, dstRect.center.y)) * (1f - factor)
                    onZoomPan(nextZ, nextPan)
                } else if (!zooming && totalTravel > 12f) {
                    val phase = if (!scrolling) "began" else "changed"
                    scrolling = true
                    sendScroll(-pan.x * 0.25f, -pan.y * 0.25f, phase)
                }
                twoFingerCentroid = centroid
            }
            pressed.size == 1 && maxPointers == 1 -> {
                val ch = pressed.first()
                val delta = ch.position - ch.previousPosition
                totalTravel += hypot(delta.x, delta.y)
                if (dragging) {
                    dragCursor = if (touchMode == TouchMode.Trackpad && dstRect.width > 0f && dstRect.height > 0f) {
                        Offset(
                            (dragCursor.x + delta.x / dstRect.width).coerceIn(0f, 1f),
                            (dragCursor.y + delta.y / dstRect.height).coerceIn(0f, 1f),
                        )
                    } else {
                        toNorm(ch.position)
                    }
                    onCursorMove(dragCursor)
                    val px = normToFramePx(dragCursor)
                    sendPointer(px.x, px.y, 1, "LeftDragged")
                } else if (totalTravel >= 18f) {
                    if (touchMode == TouchMode.Trackpad && dstRect.width > 0f && dstRect.height > 0f) {
                        val next = Offset(
                            (getCursorNorm().x + delta.x / dstRect.width).coerceIn(0f, 1f),
                            (getCursorNorm().y + delta.y / dstRect.height).coerceIn(0f, 1f),
                        )
                        dragCursor = next
                        onCursorMove(next)
                        val px = normToFramePx(next)
                        sendPointer(px.x, px.y, 0, "Moved")
                    } else if (getZoom() > 1.01f) {
                        panning = true
                        onZoomPan(getZoom(), getPan() + delta)
                    }
                }
            }
        }
        ev.changes.forEach { it.consume() }
    }
    @Suppress("UNUSED_VALUE")
    twoFingerCentroid = Offset.Zero
}
