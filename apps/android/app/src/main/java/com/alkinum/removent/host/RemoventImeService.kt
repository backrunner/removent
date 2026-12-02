package com.alkinum.removent.host

import android.content.ComponentName
import android.content.Context
import android.inputmethodservice.InputMethodService
import android.os.SystemClock
import android.provider.Settings
import android.view.InputDevice
import android.view.KeyEvent
import android.view.inputmethod.InputMethodManager
import java.lang.ref.WeakReference

class RemoventImeService : InputMethodService() {
    override fun onCreate() {
        super.onCreate()
        activeRef = WeakReference(this)
    }

    override fun onDestroy() {
        if (activeRef.get() === this) {
            activeRef = WeakReference(null)
        }
        super.onDestroy()
    }

    companion object {
        @Volatile
        private var activeRef: WeakReference<RemoventImeService> = WeakReference(null)

        fun isEnabled(context: Context): Boolean {
            val expected = ComponentName(context, RemoventImeService::class.java)
            val imm = context.getSystemService(InputMethodManager::class.java) ?: return false
            return imm.enabledInputMethodList.any { it.component == expected }
        }

        fun isSelected(context: Context): Boolean {
            if (activeRef.get() != null) return true
            val expected = ComponentName(context, RemoventImeService::class.java)
            val current = Settings.Secure.getString(
                context.contentResolver,
                Settings.Secure.DEFAULT_INPUT_METHOD,
            ) ?: return false
            return ComponentName.unflattenFromString(current) == expected
        }

        fun showInputMethodPicker(context: Context) {
            context.getSystemService(InputMethodManager::class.java)?.showInputMethodPicker()
        }

        fun commitText(text: String): Boolean {
            val ic = activeRef.get()?.currentInputConnection ?: return false
            return ic.commitText(text, 1)
        }

        fun sendKey(keyCode: Int, metaState: Int, down: Boolean): Boolean {
            val ic = activeRef.get()?.currentInputConnection ?: return false
            val now = SystemClock.uptimeMillis()
            return ic.sendKeyEvent(
                KeyEvent(
                    now,
                    now,
                    if (down) KeyEvent.ACTION_DOWN else KeyEvent.ACTION_UP,
                    keyCode,
                    0,
                    metaState,
                    -1,
                    0,
                    0,
                    InputDevice.SOURCE_KEYBOARD,
                )
            )
        }
    }
}
