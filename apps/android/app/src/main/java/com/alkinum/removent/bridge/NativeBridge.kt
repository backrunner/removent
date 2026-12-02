package com.alkinum.removent.bridge

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.os.Handler
import android.os.Looper
import com.alkinum.removent.host.RemoventAccessibilityService
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

object NativeBridge {
    @Volatile
    private var loaded = false

    fun ensureLoaded(context: Context) {
        if (loaded) return
        synchronized(this) {
            if (loaded) return
            System.loadLibrary("removent_mobile")
            loaded = true
            val appCtx = context.applicationContext
            val keystore = AndroidKeystoreStore(appCtx)
            val clipboard = AndroidClipboardBridge(appCtx)
            val accessibility = AndroidAccessibilityBridge(appCtx)
            nativeRegisterBridges(keystore, clipboard, accessibility)
        }
    }

    @JvmStatic external fun nativeRegisterBridges(keystore: Any, clipboard: Any, accessibility: Any)
    @JvmStatic external fun nativeCreate(path: String, name: String): Long
    @JvmStatic external fun nativeDestroy(engine: Long)
    @JvmStatic external fun nativeCall(engine: Long, command: String): String?
    @JvmStatic external fun nativePollEvent(engine: Long): String?
    @JvmStatic external fun nativeNativeCredentials(path: String, command: String): String?
    @JvmStatic external fun nativeDiscoveryHost(addressesJson: String): String?
    @JvmStatic external fun nativeSetNetworkOnline(online: Boolean)
    @JvmStatic external fun nativeBlitFrame(enginePtr: Long, expectedGen: Long, bitmap: Bitmap): Long
    @JvmStatic external fun nativeAudioStart(enginePtr: Long, generation: Long, rate: Int): Boolean
    @JvmStatic external fun nativeAudioStop()
    @JvmStatic external fun nativeAudioIsDisconnected(): Boolean

    @JvmStatic external fun nativeHostUpdateDisplay(wPx: Int, hPx: Int, dpi: Int, fps: Int)
    @JvmStatic external fun nativeHostSetPermissions(captureOk: Boolean, accessibilityOk: Boolean)
    @JvmStatic external fun nativeHostPushVideoFrame(rgba: ByteArray, width: Int, height: Int, ptsUs: Long): Boolean
    @JvmStatic external fun nativeHostPushAudioFrame(pcm: ShortArray, ptsUs: Long): Boolean
    @JvmStatic external fun nativeHostCaptureStopped(reason: String, unauthorized: Boolean)
    @JvmStatic external fun nativeHostIsCaptureActive(): Boolean
    @JvmStatic external fun nativeHostStart(configJson: String, bridge: Any): String?
    @JvmStatic external fun nativeHostStop()
    @JvmStatic external fun nativeHostKickController(): String?
    @JvmStatic external fun nativeHostStatus(): String
    @JvmStatic external fun nativeHostManualInput(held: Boolean)
    @JvmStatic external fun nativeHostPairedPeers(dataDir: String): String
    @JvmStatic external fun nativeHostSetPeerAutomation(dataDir: String, fpHex: String, allowed: Boolean): Boolean
    @JvmStatic external fun nativeHostRemovePeer(dataDir: String, fpHex: String): Boolean
    @JvmStatic external fun nativeHostOtpSetup(dataDir: String, deviceName: String, regenerate: Boolean): String
    @JvmStatic external fun nativeHostInvitationStatus(dataDir: String): String
    @JvmStatic external fun nativeHostGenerateInvitation(dataDir: String): String
    @JvmStatic external fun nativeHostRevokeInvitation(dataDir: String): Boolean
    @JvmStatic external fun nativeHostLoadRelay(dataDir: String): String
    @JvmStatic external fun nativeHostSaveRelay(dataDir: String, configJson: String): String?
}

class AndroidClipboardBridge(private val context: Context) {
    private val manager: ClipboardManager?
        get() = context.getSystemService(ClipboardManager::class.java)

    private val changeCounter = AtomicLong(1L)
    private val pendingSelfCallbacks = AtomicInteger(0)
    @Volatile
    private var lastClipTimestamp = -1L

    private val listener = ClipboardManager.OnPrimaryClipChangedListener {
        val pending = pendingSelfCallbacks.get()
        if (pending > 0 && pendingSelfCallbacks.compareAndSet(pending, pending - 1)) {
            return@OnPrimaryClipChangedListener
        }
        lastClipTimestamp = manager?.primaryClipDescription?.timestamp ?: lastClipTimestamp
        changeCounter.incrementAndGet()
    }

    init {
        Handler(Looper.getMainLooper()).post {
            runCatching { manager?.addPrimaryClipChangedListener(listener) }
        }
    }

    @Suppress("unused")
    fun changeCount(): Long {
        val ts = runCatching { manager?.primaryClipDescription?.timestamp ?: -1L }.getOrDefault(-1L)
        if (ts > 0L && ts != lastClipTimestamp) {
            lastClipTimestamp = ts
            changeCounter.incrementAndGet()
        }
        return changeCounter.get()
    }

    @Suppress("unused")
    fun readText(): String? {
        val clip = manager?.primaryClip ?: return null
        if (clip.itemCount == 0) return null
        return clip.getItemAt(0).coerceToText(context)?.toString()
    }

    @Suppress("unused")
    fun writeText(text: String): String? {
        return try {
            pendingSelfCallbacks.incrementAndGet()
            changeCounter.incrementAndGet()
            manager?.setPrimaryClip(ClipData.newPlainText("Removent", text))
            lastClipTimestamp = manager?.primaryClipDescription?.timestamp ?: lastClipTimestamp
            null
        } catch (t: Throwable) {
            pendingSelfCallbacks.updateAndGet { v -> maxOf(0, v - 1) }
            t.message ?: "Clipboard write failed"
        }
    }
}

class AndroidAccessibilityBridge(private val context: Context) {
    @Suppress("unused")
    fun screenshotJson(requestJson: String): String {
        return RemoventAccessibilityService.captureScreenshotJson(requestJson)
    }

    @Suppress("unused")
    fun stateJson(): String {
        return RemoventAccessibilityService.collectStateJson()
    }

    @Suppress("unused")
    fun executeAction(actionJson: String): String {
        return RemoventAccessibilityService.executeAutomationAction(context, actionJson)
    }
}
