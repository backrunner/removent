package com.alkinum.removent.host

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.IBinder
import android.os.SystemClock
import android.view.InputDevice
import android.view.InputEvent
import android.view.KeyEvent

/**
 * Optional Shizuku integration checked reflectively so deployments without
 * the Shizuku SDK run without link failures and fall back to AccessibilityService.
 */
object ShizukuDispatcher {
    private const val SHIZUKU_PACKAGE = "moe.shizuku.privileged.api"

    fun isInstalled(context: Context): Boolean {
        return try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                context.packageManager.getPackageInfo(SHIZUKU_PACKAGE, PackageManager.PackageInfoFlags.of(0))
            } else {
                @Suppress("DEPRECATION")
                context.packageManager.getPackageInfo(SHIZUKU_PACKAGE, 0)
            }
            true
        } catch (_: Throwable) {
            false
        }
    }

    fun isAuthorized(): Boolean {
        return try {
            val cls = Class.forName("rikka.shizuku.Shizuku")
            val ping = cls.getMethod("pingBinder").invoke(null) as? Boolean ?: false
            if (!ping) return false
            val granted = cls.getMethod("checkSelfPermission").invoke(null) as? Int ?: -1
            granted == PackageManager.PERMISSION_GRANTED
        } catch (_: Throwable) {
            false
        }
    }

    fun requestPermission(requestCode: Int = 1001) {
        try {
            val cls = Class.forName("rikka.shizuku.Shizuku")
            cls.getMethod("requestPermission", Int::class.javaPrimitiveType).invoke(null, requestCode)
        } catch (_: Throwable) {
        }
    }

    fun injectKeyEvent(keyCode: Int, metaState: Int, down: Boolean): Boolean {
        if (!isAuthorized()) return false
        return try {
            val sm = Class.forName("android.os.ServiceManager")
            val rawBinder = sm.getMethod("getService", String::class.java)
                .invoke(null, "input") as? IBinder ?: return false
            val binderWrapperCls = Class.forName("rikka.shizuku.ShizukuBinderWrapper")
            val wrapped = binderWrapperCls.getConstructor(IBinder::class.java).newInstance(rawBinder)
            val stubCls = Class.forName("android.hardware.input.IInputManager\$Stub")
            val iInput = stubCls.getMethod("asInterface", IBinder::class.java).invoke(null, wrapped)
            val now = SystemClock.uptimeMillis()
            val event = KeyEvent(
                now,
                now,
                if (down) KeyEvent.ACTION_DOWN else KeyEvent.ACTION_UP,
                keyCode,
                0,
                metaState,
                -1,
                0,
                KeyEvent.FLAG_FROM_SYSTEM,
                InputDevice.SOURCE_KEYBOARD,
            )
            val inject = iInput.javaClass.getMethod(
                "injectInputEvent",
                InputEvent::class.java,
                Int::class.javaPrimitiveType,
            )
            inject.invoke(iInput, event, 0) as? Boolean ?: false
        } catch (_: Throwable) {
            false
        }
    }
}
