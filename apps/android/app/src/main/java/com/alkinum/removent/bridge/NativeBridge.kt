package com.alkinum.removent.bridge

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import com.alkinum.removent.host.RemoventAccessibilityService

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
    @JvmStatic external fun nativeBlitFrame(enginePtr: Long, expectedGen: Long, bitmap: Bitmap): Long
    @JvmStatic external fun nativeAudioStart(enginePtr: Long, generation: Long, rate: Int): Boolean
    @JvmStatic external fun nativeAudioStop()
    @JvmStatic external fun nativeAudioIsDisconnected(): Boolean

    @JvmStatic external fun nativeHostUpdateDisplay(wPx: Int, hPx: Int, dpi: Int, fps: Int)
    @JvmStatic external fun nativeHostSetPermissions(captureOk: Boolean, accessibilityOk: Boolean)
    @JvmStatic external fun nativeHostPushVideoFrame(rgba: ByteArray, width: Int, height: Int, ptsUs: Long): Boolean
    @JvmStatic external fun nativeHostPushAudioFrame(pcm: ShortArray, ptsUs: Long): Boolean
    @JvmStatic external fun nativeHostCaptureStopped(reason: String, unauthorized: Boolean)
    @JvmStatic external fun nativeHostStart(configJson: String, bridge: Any): String?
    @JvmStatic external fun nativeHostStop()
    @JvmStatic external fun nativeHostKickController(): String?
    @JvmStatic external fun nativeHostStatus(): String
    @JvmStatic external fun nativeHostManualInput(held: Boolean)
    @JvmStatic external fun nativeHostPairedPeers(dataDir: String): String
    @JvmStatic external fun nativeHostSetPeerAutomation(dataDir: String, fpHex: String, allowed: Boolean): Boolean
    @JvmStatic external fun nativeHostRemovePeer(dataDir: String, fpHex: String): Boolean
}

class AndroidClipboardBridge(private val context: Context) {
    private val manager: ClipboardManager?
        get() = context.getSystemService(ClipboardManager::class.java)

    @Suppress("unused")
    fun readText(): String? {
        val clip = manager?.primaryClip ?: return null
        if (clip.itemCount == 0) return null
        return clip.getItemAt(0).coerceToText(context)?.toString()
    }

    @Suppress("unused")
    fun writeText(text: String): String? {
        return try {
            manager?.setPrimaryClip(ClipData.newPlainText("Removent", text))
            null
        } catch (t: Throwable) {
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
        return RemoventAccessibilityService.collectStateJson(context)
    }

    @Suppress("unused")
    fun executeAction(actionJson: String): String {
        return RemoventAccessibilityService.executeAutomationAction(context, actionJson)
    }
}
