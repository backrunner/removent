package com.alkinum.removent.host

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.accessibilityservice.GestureDescription.StrokeDescription
import android.content.Context
import android.content.Intent
import android.graphics.Path
import android.graphics.Rect
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.view.KeyEvent
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import com.alkinum.removent.bridge.NativeBridge
import org.json.JSONArray
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.max
import kotlin.math.roundToInt

class RemoventAccessibilityService : AccessibilityService() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val gestureLock = Any()
    private val heldPoints = LinkedHashMap<Int, Pair<Float, Float>>()
    private val activeStrokes = LinkedHashMap<Int, StrokeDescription>()
    private var dispatchingGesture = false
    private var pendingGestureStep: (() -> Unit)? = null

    @Volatile
    private var lastInjectedAtMs: Long = 0L

    override fun onServiceConnected() {
        super.onServiceConnected()
        instance = this
        NativeBridge.nativeHostSetPermissions(RemoventHostService.hasProjectionPermission, true)
    }

    override fun onUnbind(intent: Intent?): Boolean {
        if (instance === this) instance = null
        NativeBridge.nativeHostSetPermissions(RemoventHostService.hasProjectionPermission, false)
        clearTouchState()
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        NativeBridge.nativeHostSetPermissions(RemoventHostService.hasProjectionPermission, false)
        clearTouchState()
        super.onDestroy()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        event ?: return
        val type = event.eventType
        val isLocalUserSignal = type == AccessibilityEvent.TYPE_TOUCH_INTERACTION_START ||
            type == AccessibilityEvent.TYPE_VIEW_CLICKED ||
            type == AccessibilityEvent.TYPE_VIEW_SCROLLED
        if (isLocalUserSignal && System.currentTimeMillis() - lastInjectedAtMs > 280L) {
            NativeBridge.nativeHostManualInput(false)
        }
    }

    override fun onInterrupt() {
        clearTouchState()
    }

    private fun clearTouchState() {
        synchronized(gestureLock) {
            heldPoints.clear()
            activeStrokes.clear()
            pendingGestureStep = null
            dispatchingGesture = false
        }
    }

    fun handleTouchFrame(phase: String, pointsJson: String): String? {
        val arr = JSONArray(pointsJson)
        val incoming = ArrayList<Triple<Int, Float, Float>>(arr.length())
        for (i in 0 until arr.length()) {
            val obj = arr.getJSONObject(i)
            incoming.add(
                Triple(
                    obj.getInt("id"),
                    obj.getDouble("x").toFloat().coerceAtLeast(0f),
                    obj.getDouble("y").toFloat().coerceAtLeast(0f),
                )
            )
        }
        mainHandler.post { scheduleTouchStep(phase, incoming) }
        return null
    }

    private fun scheduleTouchStep(phase: String, points: List<Triple<Int, Float, Float>>) {
        synchronized(gestureLock) {
            val step = { runTouchStep(phase, points) }
            if (dispatchingGesture) {
                pendingGestureStep = step
                return
            }
            step()
        }
    }

    private fun runTouchStep(phase: String, points: List<Triple<Int, Float, Float>>) {
        lastInjectedAtMs = System.currentTimeMillis()
        val builder = GestureDescription.Builder()
        var strokeCount = 0
        when (phase) {
            "down" -> {
                for ((id, x, y) in points) {
                    val prev = heldPoints[id]
                    val prevStroke = activeStrokes[id]
                    val path = Path().apply {
                        if (prev != null && prevStroke != null) {
                            moveTo(prev.first, prev.second)
                            lineTo(x, y)
                        } else {
                            moveTo(x, y)
                        }
                    }
                    val stroke = if (prevStroke != null) {
                        prevStroke.continueStroke(path, 0L, 18L, true)
                    } else {
                        StrokeDescription(path, 0L, 18L, true)
                    }
                    heldPoints[id] = x to y
                    activeStrokes[id] = stroke
                    builder.addStroke(stroke)
                    strokeCount++
                }
            }
            "move" -> {
                for ((id, x, y) in points) {
                    val prev = heldPoints[id] ?: (x to y)
                    val path = Path().apply {
                        moveTo(prev.first, prev.second)
                        lineTo(x, y)
                    }
                    val prevStroke = activeStrokes[id]
                    val stroke = if (prevStroke != null) {
                        prevStroke.continueStroke(path, 0L, 18L, true)
                    } else {
                        StrokeDescription(path, 0L, 18L, true)
                    }
                    heldPoints[id] = x to y
                    activeStrokes[id] = stroke
                    builder.addStroke(stroke)
                    strokeCount++
                }
            }
            "up", "cancel" -> {
                val releaseIds = if (phase == "cancel" || points.isEmpty()) {
                    activeStrokes.keys.toList()
                } else {
                    points.map { it.first }
                }
                val pointMap = points.associate { it.first to (it.second to it.third) }
                for (id in releaseIds) {
                    val endPt = pointMap[id] ?: heldPoints[id] ?: continue
                    val prev = heldPoints[id] ?: endPt
                    val path = Path().apply {
                        moveTo(prev.first, prev.second)
                        lineTo(endPt.first, endPt.second)
                    }
                    val prevStroke = activeStrokes.remove(id)
                    heldPoints.remove(id)
                    val stroke = if (prevStroke != null) {
                        prevStroke.continueStroke(path, 0L, 16L, false)
                    } else {
                        StrokeDescription(path, 0L, 16L, false)
                    }
                    builder.addStroke(stroke)
                    strokeCount++
                }
                for ((id, pt) in heldPoints) {
                    val prevStroke = activeStrokes[id] ?: continue
                    val path = Path().apply {
                        moveTo(pt.first, pt.second)
                        lineTo(pt.first, pt.second)
                    }
                    val continued = prevStroke.continueStroke(path, 0L, 18L, true)
                    activeStrokes[id] = continued
                    builder.addStroke(continued)
                    strokeCount++
                }
            }
        }
        if (strokeCount == 0) {
            dispatchingGesture = false
            return
        }
        dispatchingGesture = true
        val ok = dispatchGesture(
            builder.build(),
            object : GestureResultCallback() {
                override fun onCompleted(gestureDescription: GestureDescription?) {
                    finishGestureStep()
                }

                override fun onCancelled(gestureDescription: GestureDescription?) {
                    synchronized(gestureLock) { activeStrokes.clear() }
                    finishGestureStep()
                }
            },
            mainHandler,
        )
        if (!ok) {
            synchronized(gestureLock) {
                activeStrokes.clear()
                dispatchingGesture = false
            }
        }
    }

    private fun finishGestureStep() {
        val next = synchronized(gestureLock) {
            dispatchingGesture = false
            val queued = pendingGestureStep
            pendingGestureStep = null
            queued
        }
        if (next != null) {
            mainHandler.post(next)
        }
    }

    fun handleSmoothScroll(x: Float, y: Float, dxMm: Double, dyMm: Double) {
        lastInjectedAtMs = System.currentTimeMillis()
        val dm = resources.displayMetrics
        val maxX = max(1f, (dm.widthPixels - 8).toFloat())
        val maxY = max(1f, (dm.heightPixels - 8).toFloat())
        val sx = x.coerceIn(8f, maxX)
        val sy = y.coerceIn(8f, maxY)
        val ex = (sx + (dxMm * 18.0).toFloat()).coerceIn(8f, maxX)
        val ey = (sy + (dyMm * 18.0).toFloat()).coerceIn(8f, maxY)
        if (kotlin.math.abs(ex - sx) < 2f && kotlin.math.abs(ey - sy) < 2f) return
        val path = Path().apply {
            moveTo(sx, sy)
            lineTo(ex, ey)
        }
        mainHandler.post {
            val stroke = StrokeDescription(path, 0L, 120L, false)
            val ok = dispatchGesture(GestureDescription.Builder().addStroke(stroke).build(), null, mainHandler)
            if (!ok) {
                val root = rootInActiveWindow ?: return@post
                val action = if (dyMm >= 0) {
                    AccessibilityNodeInfo.ACTION_SCROLL_BACKWARD
                } else {
                    AccessibilityNodeInfo.ACTION_SCROLL_FORWARD
                }
                root.performAction(action)
            }
        }
    }

    fun handleSystemAction(action: String): String? {
        lastInjectedAtMs = System.currentTimeMillis()
        val ok = when (action) {
            "back" -> performGlobalAction(GLOBAL_ACTION_BACK)
            "home" -> performGlobalAction(GLOBAL_ACTION_HOME)
            "recents" -> performGlobalAction(GLOBAL_ACTION_RECENTS)
            "notifications" -> performGlobalAction(GLOBAL_ACTION_NOTIFICATIONS)
            "quick_settings" -> performGlobalAction(GLOBAL_ACTION_QUICK_SETTINGS)
            "lock_screen" -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                performGlobalAction(GLOBAL_ACTION_LOCK_SCREEN)
            } else {
                false
            }
            "volume_up" -> adjustVolume(AudioManager.ADJUST_RAISE)
            "volume_down" -> adjustVolume(AudioManager.ADJUST_LOWER)
            "rotate_screen" -> toggleAutoRotate()
            else -> false
        }
        return if (ok) null else "System action unsupported or failed: $action"
    }

    private fun adjustVolume(direction: Int): Boolean {
        val am = getSystemService(AudioManager::class.java) ?: return false
        am.adjustStreamVolume(AudioManager.STREAM_MUSIC, direction, AudioManager.FLAG_SHOW_UI)
        return true
    }

    private fun toggleAutoRotate(): Boolean {
        if (!Settings.System.canWrite(this)) return false
        return try {
            val cur = Settings.System.getInt(contentResolver, Settings.System.ACCELEROMETER_ROTATION, 0)
            Settings.System.putInt(contentResolver, Settings.System.ACCELEROMETER_ROTATION, if (cur == 0) 1 else 0)
        } catch (_: Throwable) {
            false
        }
    }

    fun dispatchSyncTapOrDrag(path: Path, durationMs: Long): Boolean {
        lastInjectedAtMs = System.currentTimeMillis()
        val latch = CountDownLatch(1)
        var succeeded = false
        val stroke = StrokeDescription(path, 0L, durationMs.coerceIn(20L, 2500L), false)
        val gesture = GestureDescription.Builder().addStroke(stroke).build()
        mainHandler.post {
            val started = dispatchGesture(
                gesture,
                object : GestureResultCallback() {
                    override fun onCompleted(gestureDescription: GestureDescription?) {
                        succeeded = true
                        latch.countDown()
                    }

                    override fun onCancelled(gestureDescription: GestureDescription?) {
                        latch.countDown()
                    }
                },
                mainHandler,
            )
            if (!started) latch.countDown()
        }
        latch.await(3, TimeUnit.SECONDS)
        return succeeded
    }

    companion object {
        @Volatile
        var instance: RemoventAccessibilityService? = null
            private set

        private val nodeCache = LinkedHashMap<String, WeakReference<AccessibilityNodeInfo>>()

        fun isEnabled(context: Context): Boolean {
            if (instance != null) return true
            val expected = "${context.packageName}/${RemoventAccessibilityService::class.java.name}"
            val enabled = Settings.Secure.getString(
                context.contentResolver,
                Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES,
            ) ?: return false
            return enabled.split(':').any { it.equals(expected, ignoreCase = true) }
        }

        fun injectTouch(phase: String, pointsJson: String): String? {
            val svc = instance ?: return "Accessibility service is not enabled"
            return svc.handleTouchFrame(phase, pointsJson)
        }

        fun injectSystemAction(action: String): String? {
            val svc = instance ?: return "Accessibility service is not enabled"
            return svc.handleSystemAction(action)
        }

        fun injectKeyPayload(payloadJson: String): String? {
            val obj = JSONObject(payloadJson)
            if (obj.optString("kind") == "scroll") {
                val svc = instance ?: return "Accessibility service is not enabled"
                val dm = svc.resources.displayMetrics
                val x = obj.optDouble("x", dm.widthPixels / 2.0).toFloat()
                val y = obj.optDouble("y", dm.heightPixels / 2.0).toFloat()
                svc.handleSmoothScroll(x, y, obj.optDouble("dx", 0.0), obj.optDouble("dy", 0.0))
                return null
            }
            val down = obj.optString("kind") == "down"
            val modifiers = obj.optInt("modifiers", 0)
            val meta = RemoventAccessibilityInput.mapModifiers(modifiers)
            val unicode = if (obj.isNull("unicode")) null else obj.optString("unicode")
            val macVk = obj.optInt("vk_code", -1)

            if (!unicode.isNullOrEmpty() && down && (modifiers and 20) == 0 && RemoventImeService.commitText(unicode)) {
                return null
            }
            val androidCode = RemoventAccessibilityInput.mapMacVkToAndroidKeyCode(macVk)
            if (androidCode != KeyEvent.KEYCODE_UNKNOWN) {
                if (ShizukuDispatcher.injectKeyEvent(androidCode, meta, down)) return null
                if (RemoventImeService.sendKey(androidCode, meta, down)) return null
            }
            if (RemoventAccessibilityInput.handleNodeFallback(instance, macVk, modifiers, down, unicode)) {
                return null
            }
            return null
        }

        fun captureScreenshotJson(requestJson: String): String {
            val req = JSONObject(requestJson)
            val maxWidth = req.optInt("max_width", 1280).coerceIn(160, 4096)
            val captured = RemoventHostService.captureLatestPng(maxWidth)
                ?: return JSONObject().put("error", "No fresh screen frame is available").toString()
            return JSONObject()
                .put("width", captured.width)
                .put("height", captured.height)
                .put("mime_type", "image/png")
                .put("captured_at_unix_ms", System.currentTimeMillis())
                .put("data", captured.base64Png)
                .toString()
        }

        fun collectStateJson(): String {
            val svc = instance
            val rootPkg = svc?.rootInActiveWindow?.packageName?.toString()
            val apps = JSONArray()
            if (!rootPkg.isNullOrBlank()) {
                apps.put(JSONObject().put("bundle_id", rootPkg).put("active", true))
            }
            return JSONObject().put("apps", apps).toString()
        }

        fun executeAutomationAction(context: Context, actionJson: String): String {
            val svc = instance ?: return JSONObject().put("error", "Accessibility service not enabled").toString()
            val req = JSONObject(actionJson)
            return when (req.optString("action")) {
                "click" -> {
                    val x = req.optDouble("x").toFloat()
                    val y = req.optDouble("y").toFloat()
                    val count = req.optInt("count", 1).coerceIn(1, 3)
                    val holdMs = max(35L, req.optLong("hold_ms", 40L))
                    var ok = true
                    repeat(count) {
                        val path = Path().apply { moveTo(x, y) }
                        if (!svc.dispatchSyncTapOrDrag(path, holdMs)) ok = false
                    }
                    actionAck(ok)
                }
                "move" -> actionAck(true)
                "drag" -> {
                    val fx = req.optDouble("from_x").toFloat()
                    val fy = req.optDouble("from_y").toFloat()
                    val tx = req.optDouble("to_x").toFloat()
                    val ty = req.optDouble("to_y").toFloat()
                    val dur = req.optLong("duration_ms", 250L).coerceIn(40L, 2500L)
                    val path = Path().apply { moveTo(fx, fy); lineTo(tx, ty) }
                    actionAck(svc.dispatchSyncTapOrDrag(path, dur))
                }
                "scroll" -> {
                    val x = req.optDouble("x").toFloat()
                    val y = req.optDouble("y").toFloat()
                    val dx = req.optDouble("dx", 0.0).toFloat()
                    val dy = req.optDouble("dy", 0.0).toFloat()
                    val path = Path().apply {
                        moveTo(x, y)
                        lineTo(x + dx.coerceIn(-400f, 400f), y + dy.coerceIn(-400f, 400f))
                    }
                    actionAck(svc.dispatchSyncTapOrDrag(path, 180L))
                }
                "type_text" -> {
                    val text = req.optString("text")
                    val committed = RemoventImeService.commitText(text) || setFocusedNodeText(svc, text)
                    actionAck(committed)
                }
                "press_key" -> {
                    val key = req.optString("key").lowercase()
                    val ok = when (key) {
                        "back", "escape" -> svc.performGlobalAction(GLOBAL_ACTION_BACK)
                        "home" -> svc.performGlobalAction(GLOBAL_ACTION_HOME)
                        "return", "enter" -> RemoventImeService.sendKey(KeyEvent.KEYCODE_ENTER, 0, true) &&
                            RemoventImeService.sendKey(KeyEvent.KEYCODE_ENTER, 0, false)
                        else -> false
                    }
                    actionAck(ok)
                }
                "open_app" -> {
                    val pkg = req.optString("bundle_id")
                    val intent = context.packageManager.getLaunchIntentForPackage(pkg)?.apply {
                        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    } ?: return JSONObject().put("error", "App package not found: $pkg").toString()
                    context.startActivity(intent)
                    JSONObject().put("status", "executed").put("bundle_id", pkg).toString()
                }
                "snapshot" -> buildSnapshotJson(svc)
                "focus" -> {
                    val node = nodeCache[req.optString("reference")]?.get()
                        ?: return JSONObject().put("error", "Stale element reference").toString()
                    actionAck(node.performAction(AccessibilityNodeInfo.ACTION_FOCUS))
                }
                "element_action" -> {
                    val node = nodeCache[req.optString("reference")]?.get()
                        ?: return JSONObject().put("error", "Stale element reference").toString()
                    val act = if (req.optString("name").contains("long", ignoreCase = true)) {
                        AccessibilityNodeInfo.ACTION_LONG_CLICK
                    } else {
                        AccessibilityNodeInfo.ACTION_CLICK
                    }
                    actionAck(node.performAction(act))
                }
                "set_value" -> {
                    val node = nodeCache[req.optString("reference")]?.get()
                        ?: return JSONObject().put("error", "Stale element reference").toString()
                    val args = Bundle().apply {
                        putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, req.optString("value"))
                    }
                    actionAck(node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args))
                }
                else -> JSONObject().put("error", "Unsupported automation action").toString()
            }
        }

        private fun setFocusedNodeText(svc: AccessibilityService, text: String): Boolean {
            val focused = svc.findFocus(AccessibilityNodeInfo.FOCUS_INPUT) ?: return false
            val args = Bundle().apply {
                putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text)
            }
            return focused.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)
        }

        private fun buildSnapshotJson(svc: AccessibilityService): String {
            nodeCache.clear()
            val root = svc.rootInActiveWindow ?: return JSONObject().put("elements", JSONArray()).toString()
            val arr = JSONArray()
            val queue = ArrayDeque<AccessibilityNodeInfo>()
            queue.add(root)
            var idx = 0
            while (queue.isNotEmpty() && arr.length() < 250) {
                val node = queue.removeFirst()
                val rect = Rect()
                node.getBoundsInScreen(rect)
                val ref = "ax-${++idx}"
                nodeCache[ref] = WeakReference(node)
                arr.put(
                    JSONObject()
                        .put("reference", ref)
                        .put("role", node.className?.toString() ?: "")
                        .put("title", node.text?.toString() ?: node.contentDescription?.toString() ?: "")
                        .put("clickable", node.isClickable)
                        .put("editable", node.isEditable)
                        .put("scrollable", node.isScrollable)
                        .put("x", rect.left)
                        .put("y", rect.top)
                        .put("width", rect.width())
                        .put("height", rect.height())
                )
                for (i in 0 until node.childCount) {
                    node.getChild(i)?.let(queue::addLast)
                }
            }
            return JSONObject().put("elements", arr).toString()
        }

        private fun actionAck(ok: Boolean): String {
            return if (ok) {
                JSONObject()
                    .put("status", "executed")
                    .put("acknowledgement", "native_api_returned")
                    .put("verify_with", "snapshot_or_screenshot")
                    .toString()
            } else {
                JSONObject().put("error", "Accessibility gesture or node action failed").toString()
            }
        }
    }
}
