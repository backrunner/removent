package com.alkinum.removent.host

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.PixelFormat
import android.graphics.drawable.Icon
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.ImageReader
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import android.util.Base64
import android.util.DisplayMetrics
import android.view.WindowManager
import androidx.core.content.ContextCompat
import com.alkinum.removent.R
import com.alkinum.removent.bridge.NativeBridge
import com.alkinum.removent.ui.MainActivity
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import kotlin.math.max
import kotlin.math.roundToInt

class RemoventHostService : Service() {
    data class ScreenshotPng(val width: Int, val height: Int, val base64Png: String)

    private var mediaProjection: MediaProjection? = null
    private var virtualDisplay: VirtualDisplay? = null
    private var imageReader: ImageReader? = null
    private var captureThread: HandlerThread? = null
    private var captureHandler: Handler? = null
    private var audioThread: Thread? = null
    private var audioRecord: AudioRecord? = null
    private var wakeLock: PowerManager.WakeLock? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    private var wifiLock: WifiManager.WifiLock? = null

    @Volatile
    private var audioRunning = false
    @Volatile
    private var forceFirstPush = true
    @Volatile
    private var lastStandbySnapshotMs = 0L
    private var curWidth = 0
    private var curHeight = 0
    private var curDpi = 160
    private var latestPackedRgba = ByteArray(0)
    private var startEpochUs = 0L

    private val projectionCallback = object : MediaProjection.Callback() {
        override fun onStop() {
            NativeBridge.nativeHostCaptureStopped("Projection stopped by user", true)
            stopSelf()
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        instance = this
        createNotificationChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopProjectionAndHost()
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_KICK -> {
                NativeBridge.nativeHostKickController()
                activePeerName = null
                refreshNotification()
                RemoventQuickSettingsService.requestUpdate(this)
                return START_NOT_STICKY
            }
        }

        val notification = buildNotification(null)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(NOTIF_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        } else {
            startForeground(NOTIF_ID, notification)
        }

        val resultCode = intent?.getIntExtra(EXTRA_RESULT_CODE, Activity.RESULT_CANCELED) ?: Activity.RESULT_CANCELED
        @Suppress("DEPRECATION")
        val data: Intent? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent?.getParcelableExtra(EXTRA_RESULT_DATA, Intent::class.java)
        } else {
            intent?.getParcelableExtra(EXTRA_RESULT_DATA)
        }
        if (resultCode != Activity.RESULT_OK || data == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        val hostConfigJson = intent?.getStringExtra(EXTRA_HOST_CONFIG) ?: return START_NOT_STICKY
        acquireLocks()
        startProjection(resultCode, data)
        val err = NativeBridge.nativeHostStart(hostConfigJson, hostBridge)
        if (!err.isNullOrBlank()) {
            hostListener?.onHostError(err)
            stopProjectionAndHost()
            stopSelf()
            return START_NOT_STICKY
        }
        isRunning = true
        activePeerName = null
        refreshNotification()
        RemoventQuickSettingsService.requestUpdate(this)
        hostListener?.onHostStarted()
        return START_NOT_STICKY
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        resizeVirtualDisplayIfNeeded()
    }

    override fun onDestroy() {
        stopProjectionAndHost()
        if (instance === this) instance = null
        super.onDestroy()
    }

    private fun startProjection(resultCode: Int, data: Intent) {
        val mgr = getSystemService(MediaProjectionManager::class.java) ?: return
        val proj = mgr.getMediaProjection(resultCode, data)
        mediaProjection = proj
        val thread = HandlerThread("removent-capture").apply { start() }
        captureThread = thread
        val handler = Handler(thread.looper)
        captureHandler = handler
        proj.registerCallback(projectionCallback, handler)

        val (w, h, dpi) = currentMetrics()
        curWidth = w
        curHeight = h
        curDpi = dpi
        forceFirstPush = true
        startEpochUs = System.nanoTime() / 1000L
        NativeBridge.nativeHostUpdateDisplay(w, h, dpi, currentRefreshRate())
        NativeBridge.nativeHostSetPermissions(true, RemoventAccessibilityService.isEnabled(this))
        hasProjectionPermission = true

        val reader = createImageReader(w, h, handler)
        imageReader = reader
        virtualDisplay = proj.createVirtualDisplay(
            "removent-display",
            w,
            h,
            dpi,
            DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
            reader.surface,
            null,
            handler,
        )
        startAudioCapture(proj)
    }

    private fun resizeVirtualDisplayIfNeeded() {
        val proj = mediaProjection ?: return
        val handler = captureHandler ?: return
        val vd = virtualDisplay ?: return
        val (w, h, dpi) = currentMetrics()
        if (w == curWidth && h == curHeight && dpi == curDpi) return
        curWidth = w
        curHeight = h
        curDpi = dpi
        forceFirstPush = true
        NativeBridge.nativeHostUpdateDisplay(w, h, dpi, currentRefreshRate())
        val nextReader = createImageReader(w, h, handler)
        val oldReader = imageReader
        vd.resize(w, h, dpi)
        vd.surface = nextReader.surface
        imageReader = nextReader
        oldReader?.setOnImageAvailableListener(null, null)
        oldReader?.close()
        check(proj === mediaProjection)
    }

    private fun createImageReader(w: Int, h: Int, handler: Handler): ImageReader {
        return ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 3).apply {
            setOnImageAvailableListener({ reader ->
                val img = try {
                    reader.acquireLatestImage()
                } catch (_: Throwable) {
                    null
                } ?: return@setOnImageAvailableListener
                try {
                    val active = NativeBridge.nativeHostIsCaptureActive()
                    val nowMs = SystemClock.elapsedRealtime()
                    if (!active && !forceFirstPush && nowMs - lastStandbySnapshotMs < 2000L) {
                        return@setOnImageAvailableListener
                    }
                    val plane = img.planes.firstOrNull() ?: return@setOnImageAvailableListener
                    val width = img.width
                    val height = img.height
                    val rowStride = plane.rowStride
                    val pixelStride = plane.pixelStride
                    val buf = plane.buffer
                    val rowBytes = width * 4
                    val need = rowBytes * height
                    if (latestPackedRgba.size != need) {
                        latestPackedRgba = ByteArray(need)
                    }
                    if (pixelStride == 4 && rowStride == rowBytes) {
                        buf.get(latestPackedRgba, 0, need)
                    } else {
                        val rowScratch = ByteArray(rowStride)
                        for (y in 0 until height) {
                            buf.position(y * rowStride)
                            val rem = minOf(rowStride, buf.remaining())
                            buf.get(rowScratch, 0, rem)
                            System.arraycopy(rowScratch, 0, latestPackedRgba, y * rowBytes, rowBytes)
                        }
                    }
                    synchronized(latestLock) {
                        latestSnapshotBytes = latestPackedRgba.copyOf()
                        latestSnapshotW = width
                        latestSnapshotH = height
                    }
                    lastStandbySnapshotMs = nowMs
                    if (active || forceFirstPush) {
                        forceFirstPush = false
                        val ptsUs = (System.nanoTime() / 1000L) - startEpochUs
                        NativeBridge.nativeHostPushVideoFrame(latestPackedRgba, width, height, ptsUs)
                    }
                } finally {
                    img.close()
                }
            }, handler)
        }
    }

    @SuppressLint("MissingPermission")
    private fun startAudioCapture(projection: MediaProjection) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return
        if (ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            return
        }
        val config = AudioPlaybackCaptureConfiguration.Builder(projection)
            .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
            .addMatchingUsage(AudioAttributes.USAGE_GAME)
            .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
            .build()
        val format = AudioFormat.Builder()
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setSampleRate(48_000)
            .setChannelMask(AudioFormat.CHANNEL_IN_STEREO)
            .build()
        val chunkShorts = 480 * 2 // 10ms stereo 48kHz
        val minBuf = AudioRecord.getMinBufferSize(48_000, AudioFormat.CHANNEL_IN_STEREO, AudioFormat.ENCODING_PCM_16BIT)
        val rec = AudioRecord.Builder()
            .setAudioFormat(format)
            .setAudioPlaybackCaptureConfig(config)
            .setBufferSizeInBytes(max(minBuf, chunkShorts * 8))
            .build()
        if (rec.state != AudioRecord.STATE_INITIALIZED) {
            rec.release()
            return
        }
        audioRecord = rec
        audioRunning = true
        rec.startRecording()
        audioThread = Thread({
            val samples = ShortArray(chunkShorts)
            while (audioRunning) {
                var offset = 0
                while (offset < chunkShorts && audioRunning) {
                    val read = rec.read(samples, offset, chunkShorts - offset, AudioRecord.READ_BLOCKING)
                    if (read <= 0) break
                    offset += read
                }
                if (offset == chunkShorts && audioRunning && NativeBridge.nativeHostIsCaptureActive()) {
                    val ptsUs = (System.nanoTime() / 1000L) - startEpochUs
                    NativeBridge.nativeHostPushAudioFrame(samples, ptsUs)
                }
            }
        }, "removent-audio-capture").apply { start() }
    }

    private fun stopProjectionAndHost() {
        isRunning = false
        activePeerName = null
        hasProjectionPermission = false
        NativeBridge.nativeHostSetPermissions(false, RemoventAccessibilityService.isEnabled(this))
        NativeBridge.nativeHostStop()
        audioRunning = false
        audioThread?.join(500)
        audioThread = null
        audioRecord?.run {
            runCatching { stop() }
            release()
        }
        audioRecord = null
        virtualDisplay?.release()
        virtualDisplay = null
        imageReader?.close()
        imageReader = null
        mediaProjection?.unregisterCallback(projectionCallback)
        mediaProjection?.stop()
        mediaProjection = null
        captureThread?.quitSafely()
        captureThread = null
        captureHandler = null
        releaseLocks()
        synchronized(latestLock) {
            latestSnapshotBytes = null
            latestSnapshotW = 0
            latestSnapshotH = 0
        }
        RemoventQuickSettingsService.requestUpdate(this)
        hostListener?.onHostStopped()
    }

    private fun currentMetrics(): Triple<Int, Int, Int> {
        val wm = getSystemService(WindowManager::class.java)
        val dpi = resources.configuration.densityDpi.coerceAtLeast(160)
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && wm != null) {
            val bounds = wm.maximumWindowMetrics.bounds
            Triple(makeEven(bounds.width()), makeEven(bounds.height()), dpi)
        } else {
            val metrics = DisplayMetrics()
            @Suppress("DEPRECATION")
            wm?.defaultDisplay?.getRealMetrics(metrics)
            Triple(makeEven(metrics.widthPixels), makeEven(metrics.heightPixels), metrics.densityDpi.coerceAtLeast(160))
        }
    }

    private fun currentRefreshRate(): Int {
        val dm = getSystemService(DisplayManager::class.java)
        val mode = dm?.getDisplay(android.view.Display.DEFAULT_DISPLAY)?.refreshRate ?: 60f
        return mode.roundToInt().coerceIn(30, 120)
    }

    private fun makeEven(v: Int): Int = max(2, v) and 1.inv()

    private fun acquireLocks() {
        getSystemService(PowerManager::class.java)?.let { pm ->
            val lock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Removent:HostSharing")
            lock.acquire(6 * 60 * 60 * 1000L)
            wakeLock = lock
        }
        applicationContext.getSystemService(WifiManager::class.java)?.let { wifi ->
            runCatching {
                val mLock = wifi.createMulticastLock("Removent:HostMdns").apply {
                    setReferenceCounted(false)
                    acquire()
                }
                multicastLock = mLock
            }
            runCatching {
                val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                } else {
                    @Suppress("DEPRECATION")
                    WifiManager.WIFI_MODE_FULL_HIGH_PERF
                }
                val wLock = wifi.createWifiLock(mode, "Removent:HostWifi").apply {
                    setReferenceCounted(false)
                    acquire()
                }
                wifiLock = wLock
            }
        }
    }

    private fun releaseLocks() {
        wakeLock?.let { if (it.isHeld) it.release() }
        wakeLock = null
        multicastLock?.let { if (it.isHeld) runCatching { it.release() } }
        multicastLock = null
        wifiLock?.let { if (it.isHeld) runCatching { it.release() } }
        wifiLock = null
    }

    private fun createNotificationChannel() {
        val mgr = getSystemService(NotificationManager::class.java) ?: return
        val ch = NotificationChannel(
            CHANNEL_ID,
            getString(R.string.host_notification_channel),
            NotificationManager.IMPORTANCE_LOW,
        )
        mgr.createNotificationChannel(ch)
    }

    private fun refreshNotification() {
        val mgr = getSystemService(NotificationManager::class.java) ?: return
        mgr.notify(NOTIF_ID, buildNotification(activePeerName))
    }

    private fun buildNotification(peerName: String?): Notification {
        val openIntent = PendingIntent.getActivity(
            this,
            1,
            Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
                putExtra(MainActivity.EXTRA_OPEN_TAB, 1)
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val stopIntent = PendingIntent.getService(
            this,
            2,
            Intent(this, RemoventHostService::class.java).apply { action = ACTION_STOP },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val title = if (peerName != null) {
            getString(R.string.host_notification_connected_title, peerName)
        } else {
            getString(R.string.host_notification_title)
        }
        val builder = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_launcher_foreground)
            .setContentTitle(title)
            .setContentText(getString(R.string.host_notification_text))
            .setContentIntent(openIntent)
            .setOngoing(true)
            .addAction(
                Notification.Action.Builder(
                    Icon.createWithResource(this, android.R.drawable.ic_menu_close_clear_cancel),
                    getString(R.string.host_stop_sharing),
                    stopIntent,
                ).build()
            )
        if (peerName != null) {
            val kickIntent = PendingIntent.getService(
                this,
                3,
                Intent(this, RemoventHostService::class.java).apply { action = ACTION_KICK },
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            builder.addAction(
                Notification.Action.Builder(
                    Icon.createWithResource(this, android.R.drawable.ic_delete),
                    getString(R.string.host_disconnect_controller),
                    kickIntent,
                ).build()
            )
        }
        return builder.build()
    }

    interface Listener {
        fun onHostStarted()
        fun onHostStopped()
        fun onHostEvent(eventJson: String)
        fun onPairingPin(pin: String)
        fun requestAdmission(peerName: String, fp16: String): Boolean
        fun onHostError(message: String)
    }

    private val hostBridge = object {
        @Suppress("unused")
        fun onHostEvent(eventJson: String): String? {
            runCatching {
                val obj = JSONObject(eventJson)
                when (obj.optString("type")) {
                    "session_started" -> {
                        activePeerName = obj.optString("peer_name").takeIf { it.isNotBlank() }
                        refreshNotification()
                        RemoventQuickSettingsService.requestUpdate(this@RemoventHostService)
                    }
                    "session_ended" -> {
                        activePeerName = null
                        refreshNotification()
                        RemoventQuickSettingsService.requestUpdate(this@RemoventHostService)
                    }
                }
            }
            hostListener?.onHostEvent(eventJson)
            return null
        }

        @Suppress("unused")
        fun onPairingPin(pin: String): String? {
            hostListener?.onPairingPin(pin)
            return null
        }

        @Suppress("unused")
        fun requestAdmission(peerName: String, fp16: String): Boolean {
            return hostListener?.requestAdmission(peerName, fp16) ?: false
        }

        @Suppress("unused")
        fun injectTouch(phase: String, pointsJson: String): String? {
            return RemoventAccessibilityService.injectTouch(phase, pointsJson)
        }

        @Suppress("unused")
        fun injectSystemAction(action: String): String? {
            return RemoventAccessibilityService.injectSystemAction(action)
        }

        @Suppress("unused")
        fun injectKey(payloadJson: String): String? {
            return RemoventAccessibilityService.injectKeyPayload(payloadJson)
        }
    }

    companion object {
        const val ACTION_START = "com.alkinum.removent.ACTION_HOST_START"
        const val ACTION_STOP = "com.alkinum.removent.ACTION_HOST_STOP"
        const val ACTION_KICK = "com.alkinum.removent.ACTION_HOST_KICK"
        const val EXTRA_RESULT_CODE = "result_code"
        const val EXTRA_RESULT_DATA = "result_data"
        const val EXTRA_HOST_CONFIG = "host_config"
        private const val CHANNEL_ID = "removent_host"
        private const val NOTIF_ID = 41

        @Volatile
        var isRunning = false
            private set

        @Volatile
        var activePeerName: String? = null
            private set

        @Volatile
        var hasProjectionPermission = false
            private set

        @Volatile
        var hostListener: Listener? = null

        @Volatile
        private var instance: RemoventHostService? = null

        private val latestLock = Any()
        private var latestSnapshotBytes: ByteArray? = null
        private var latestSnapshotW = 0
        private var latestSnapshotH = 0

        fun captureLatestPng(maxWidth: Int): ScreenshotPng? {
            val bytes: ByteArray
            val w: Int
            val h: Int
            synchronized(latestLock) {
                bytes = latestSnapshotBytes?.copyOf() ?: return null
                w = latestSnapshotW
                h = latestSnapshotH
            }
            if (w <= 0 || h <= 0) return null
            val bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
            bmp.copyPixelsFromBuffer(java.nio.ByteBuffer.wrap(bytes))
            val outBmp = if (w > maxWidth && maxWidth > 0) {
                val targetH = max(1, (h.toDouble() * maxWidth / w).roundToInt())
                Bitmap.createScaledBitmap(bmp, maxWidth, targetH, true).also {
                    if (it !== bmp) bmp.recycle()
                }
            } else {
                bmp
            }
            val stream = ByteArrayOutputStream()
            outBmp.compress(Bitmap.CompressFormat.PNG, 100, stream)
            val fw = outBmp.width
            val fh = outBmp.height
            outBmp.recycle()
            return ScreenshotPng(fw, fh, Base64.encodeToString(stream.toByteArray(), Base64.NO_WRAP))
        }
    }
}
