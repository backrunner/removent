package com.alkinum.removent.host

import android.accessibilityservice.AccessibilityService
import android.os.Build
import android.os.Bundle
import android.view.KeyEvent
import android.view.accessibility.AccessibilityNodeInfo

internal object RemoventAccessibilityInput {
    private const val MOD_SHIFT = 2
    private const val MOD_CTRL = 4
    private const val MOD_ALT = 8
    private const val MOD_META = 16

    fun mapModifiers(bits: Int): Int {
        var meta = 0
        if (bits and MOD_SHIFT != 0) meta = meta or KeyEvent.META_SHIFT_ON
        if (bits and MOD_CTRL != 0) meta = meta or KeyEvent.META_CTRL_ON
        if (bits and MOD_ALT != 0) meta = meta or KeyEvent.META_ALT_ON
        if (bits and MOD_META != 0) meta = meta or KeyEvent.META_META_ON
        return meta
    }

    fun handleNodeFallback(
        svc: AccessibilityService?,
        macVk: Int,
        modifiers: Int,
        down: Boolean,
        unicode: String?,
    ): Boolean {
        if (!down || svc == null) return false
        val hasPrimaryShortcut = (modifiers and (MOD_CTRL or MOD_META)) != 0
        val focused = svc.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)

        if (hasPrimaryShortcut && focused != null) {
            when (macVk) {
                0x00 -> { // A: select all
                    val len = focused.text?.length ?: 0
                    val args = Bundle().apply {
                        putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, 0)
                        putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, len)
                    }
                    return focused.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, args)
                }
                0x08 -> return focused.performAction(AccessibilityNodeInfo.ACTION_COPY) // C
                0x07 -> return focused.performAction(AccessibilityNodeInfo.ACTION_CUT) // X
                0x09 -> return focused.performAction(AccessibilityNodeInfo.ACTION_PASTE) // V
            }
        }

        if (!unicode.isNullOrEmpty() && !hasPrimaryShortcut && focused != null && focused.isEditable) {
            return insertIntoNode(focused, unicode)
        }

        return when (macVk) {
            0x33 -> deleteFromNode(focused) // Backspace
            0x24, 0x4C -> { // Enter
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && focused != null) {
                    focused.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.id)
                } else {
                    false
                }
            }
            0x35 -> svc.performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK) // Escape
            else -> false
        }
    }

    private fun insertIntoNode(node: AccessibilityNodeInfo, text: String): Boolean {
        val current = node.text?.toString() ?: ""
        val selStart = node.textSelectionStart.coerceIn(0, current.length)
        val selEnd = node.textSelectionEnd.coerceIn(0, current.length)
        val lo = minOf(selStart, selEnd)
        val hi = maxOf(selStart, selEnd)
        val next = current.substring(0, lo) + text + current.substring(hi)
        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, next)
        }
        if (!node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)) return false
        val cursor = lo + text.length
        val selArgs = Bundle().apply {
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, cursor)
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, cursor)
        }
        node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, selArgs)
        return true
    }

    private fun deleteFromNode(node: AccessibilityNodeInfo?): Boolean {
        if (node == null || !node.isEditable) return false
        val current = node.text?.toString() ?: return false
        if (current.isEmpty()) return true
        val selStart = node.textSelectionStart.coerceIn(0, current.length)
        val selEnd = node.textSelectionEnd.coerceIn(0, current.length)
        val lo = minOf(selStart, selEnd)
        val hi = maxOf(selStart, selEnd)
        val deleteFrom = if (lo != hi) lo else Character.offsetByCodePoints(current, lo, -1).coerceAtLeast(0)
        val next = current.substring(0, deleteFrom) + current.substring(hi)
        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, next)
        }
        if (!node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)) return false
        val selArgs = Bundle().apply {
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, deleteFrom)
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, deleteFrom)
        }
        node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, selArgs)
        return true
    }

    fun mapMacVkToAndroidKeyCode(vk: Int): Int = when (vk) {
        0x00 -> KeyEvent.KEYCODE_A; 0x0B -> KeyEvent.KEYCODE_B; 0x08 -> KeyEvent.KEYCODE_C
        0x02 -> KeyEvent.KEYCODE_D; 0x0E -> KeyEvent.KEYCODE_E; 0x03 -> KeyEvent.KEYCODE_F
        0x05 -> KeyEvent.KEYCODE_G; 0x04 -> KeyEvent.KEYCODE_H; 0x22 -> KeyEvent.KEYCODE_I
        0x26 -> KeyEvent.KEYCODE_J; 0x28 -> KeyEvent.KEYCODE_K; 0x25 -> KeyEvent.KEYCODE_L
        0x2E -> KeyEvent.KEYCODE_M; 0x2D -> KeyEvent.KEYCODE_N; 0x1F -> KeyEvent.KEYCODE_O
        0x23 -> KeyEvent.KEYCODE_P; 0x0C -> KeyEvent.KEYCODE_Q; 0x0F -> KeyEvent.KEYCODE_R
        0x01 -> KeyEvent.KEYCODE_S; 0x11 -> KeyEvent.KEYCODE_T; 0x20 -> KeyEvent.KEYCODE_U
        0x09 -> KeyEvent.KEYCODE_V; 0x0D -> KeyEvent.KEYCODE_W; 0x07 -> KeyEvent.KEYCODE_X
        0x10 -> KeyEvent.KEYCODE_Y; 0x06 -> KeyEvent.KEYCODE_Z
        0x12 -> KeyEvent.KEYCODE_1; 0x13 -> KeyEvent.KEYCODE_2; 0x14 -> KeyEvent.KEYCODE_3
        0x15 -> KeyEvent.KEYCODE_4; 0x17 -> KeyEvent.KEYCODE_5; 0x16 -> KeyEvent.KEYCODE_6
        0x1A -> KeyEvent.KEYCODE_7; 0x1C -> KeyEvent.KEYCODE_8; 0x19 -> KeyEvent.KEYCODE_9
        0x1D -> KeyEvent.KEYCODE_0
        0x18 -> KeyEvent.KEYCODE_EQUALS; 0x1B -> KeyEvent.KEYCODE_MINUS
        0x1E -> KeyEvent.KEYCODE_RIGHT_BRACKET; 0x21 -> KeyEvent.KEYCODE_LEFT_BRACKET
        0x27 -> KeyEvent.KEYCODE_APOSTROPHE; 0x29 -> KeyEvent.KEYCODE_SEMICOLON
        0x2A -> KeyEvent.KEYCODE_BACKSLASH; 0x2B -> KeyEvent.KEYCODE_COMMA
        0x2C -> KeyEvent.KEYCODE_SLASH; 0x2F -> KeyEvent.KEYCODE_PERIOD
        0x32 -> KeyEvent.KEYCODE_GRAVE
        0x24, 0x4C -> KeyEvent.KEYCODE_ENTER
        0x30 -> KeyEvent.KEYCODE_TAB
        0x31 -> KeyEvent.KEYCODE_SPACE
        0x33 -> KeyEvent.KEYCODE_DEL
        0x35 -> KeyEvent.KEYCODE_ESCAPE
        0x73 -> KeyEvent.KEYCODE_MOVE_HOME
        0x75 -> KeyEvent.KEYCODE_FORWARD_DEL
        0x77 -> KeyEvent.KEYCODE_MOVE_END
        0x74 -> KeyEvent.KEYCODE_PAGE_UP
        0x79 -> KeyEvent.KEYCODE_PAGE_DOWN
        0x7B -> KeyEvent.KEYCODE_DPAD_LEFT
        0x7C -> KeyEvent.KEYCODE_DPAD_RIGHT
        0x7D -> KeyEvent.KEYCODE_DPAD_DOWN
        0x7E -> KeyEvent.KEYCODE_DPAD_UP
        0x7A -> KeyEvent.KEYCODE_F1; 0x78 -> KeyEvent.KEYCODE_F2; 0x63 -> KeyEvent.KEYCODE_F3
        0x76 -> KeyEvent.KEYCODE_F4; 0x60 -> KeyEvent.KEYCODE_F5; 0x61 -> KeyEvent.KEYCODE_F6
        0x62 -> KeyEvent.KEYCODE_F7; 0x64 -> KeyEvent.KEYCODE_F8; 0x65 -> KeyEvent.KEYCODE_F9
        0x6D -> KeyEvent.KEYCODE_F10; 0x67 -> KeyEvent.KEYCODE_F11; 0x6F -> KeyEvent.KEYCODE_F12
        else -> KeyEvent.KEYCODE_UNKNOWN
    }
}
