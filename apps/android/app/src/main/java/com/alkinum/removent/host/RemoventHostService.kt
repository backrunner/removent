package com.alkinum.removent.host

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.ImageReader
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.PowerManager
import android.util.Base64
import android.util.DisplayMetrics
import android.view.WindowManager
import androidx.core.content.ContextCompat
import com.alkinum.removent.R
import com.alkinum.removent.bridge.NativeBridge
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

    @Volatile
    private var audioRunning = false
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
        if (intent?.action == ACTION_STOP) {
            stopProjectionAndHost()
            stopSelf()
            return START_NOT_STICKY
        }

        val notification = buildNotification()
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
        startProjection(resultCode, data)
        val err = NativeBridge.nativeHostStart(hostConfigJson, hostBridge)
        if (!err.isNullOrBlank()) {
            hostListener?.onHostError(err)
            stopProjectionAndHost()
            stopSelf()
            return START_NOT_STICKY
        }
        acquireWakeLock()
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
        NativeBridge.nativeHostUpdateDisplay(w, h, dpi, currentRefreshRate())
        val nextReader = createImageReader(w, h, handler)
        val oldReader = imageReader
        vd.resize(w, h, dpi)
        vd.surface = nextReader.surface
        imageReader = nextReader
        oldReader?.setOnImageAvailableListener(null, null)
        oldReader?.close()
        // Re-assert MediaProjection reference stays retained by instance field.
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
                    val ptsUs = (System.nanoTime() / 1000L) - startEpochUs
                    NativeBridge.nativeHostPushVideoFrame(latestPackedRgba, width, height, ptsUs)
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
                val read = rec.read(samples, 0, chunkShorts, AudioRecord.READ_BLOCKING)
                if (read > 0) {
                    val ptsUs = (System.nanoTime() / 1000L) - startEpochUs
                    val payload = if (read == samples.size) samples else samples.copyOf(read)
                    NativeBridge.nativeHostPushAudioFrame(payload, ptsUs)
                }
            }
        }, "removent-audio-capture").apply { start() }
    }

    private fun stopProjectionAndHost() {
        hasProjectionPermission = false
        NativeBridge.nativeHostSetPermissions(false, RemoventAccessibilityService.isEnabled(this))
        NativeBridge.nativeHostStop()
        audioRunning = false
        audioThread?.join(500)
        audioThread = null
        audioRecord?.run {
            try {
                stop()
            } catch (_: Throwable) {
            }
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
        wakeLock?.let { if (it.isHeld) it.release() }
        wakeLock = null
        synchronized(latestLock) {
            latestSnapshotBytes = null
            latestSnapshotW = 0
            latestSnapshotH = 0
        }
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

    private fun makeEven(v: Int): Int {
        val clamped = max(2, v)
        return clamped and 1.inv()
    }

    private fun acquireWakeLock() {
        val pm = getSystemService(PowerManager::class.java) ?: return
        val lock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Removent:HostSharing")
        lock.acquire(6 * 60 * 60 * 1000L)
        wakeLock = lock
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

    private fun buildNotification(): Notification {
        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_menu_share)
            .setContentTitle(getString(R.string.host_notification_title))
            .setContentText(getString(R.string.host_notification_text))
            .setOngoing(true)
            .build()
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
            return RemoventAccessibilityService.injectKeyPayload(this@RemoventHostService, payloadJson)
        }
    }

    companion object {
        const val ACTION_START = "com.alkinum.removent.ACTION_HOST_START"
        const val ACTION_STOP = "com.alkinum.removent.ACTION_HOST_STOP"
        const val EXTRA_RESULT_CODE = "result_code"
        const val EXTRA_RESULT_DATA = "result_data"
        const val EXTRA_HOST_CONFIG = "host_config"
        private const val CHANNEL_ID = "removent_host"
        private const val NOTIF_ID = 41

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
