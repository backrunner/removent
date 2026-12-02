package com.alkinum.removent.ui

import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp

@Composable
fun RemoteKeyboardBridge(
    visible: Boolean,
    modifiers: Int,
    model: ControllerViewModel,
) {
    val focusRequester = remember { FocusRequester() }
    val keyboardController = LocalSoftwareKeyboardController.current
    var buffer by remember { mutableStateOf(" ") }

    LaunchedEffect(visible) {
        if (visible) {
            focusRequester.requestFocus()
            keyboardController?.show()
        } else {
            keyboardController?.hide()
        }
    }

    if (!visible) return

    BasicTextField(
        value = buffer,
        onValueChange = { next ->
            when {
                next.length > 1 -> {
                    val typed = next.drop(1)
                    if (modifiers != 0 && typed.length == 1) {
                        val mapped = RemoteKeyMapper.macVkForAscii(typed[0])
                        if (mapped != null) {
                            val (code, implicitShift) = mapped
                            val effectiveMods = modifiers or (if (implicitShift) 2 else 0)
                            model.sendKey(code, effectiveMods, true)
                            model.sendKey(code, 0, false)
                        } else {
                            model.sendText(typed)
                        }
                    } else {
                        model.sendText(typed)
                    }
                    buffer = " "
                }
                next.isEmpty() -> {
                    model.sendKey(51, modifiers, true)
                    model.sendKey(51, 0, false)
                    buffer = " "
                }
            }
        },
        keyboardOptions = KeyboardOptions(
            capitalization = KeyboardCapitalization.None,
            autoCorrectEnabled = false,
            keyboardType = KeyboardType.Ascii,
        ),
        modifier = Modifier
            .size(1.dp)
            .alpha(0.01f)
            .focusRequester(focusRequester)
            .onPreviewKeyEvent { ev ->
                val down = when (ev.type) {
                    KeyEventType.KeyDown -> true
                    KeyEventType.KeyUp -> false
                    else -> return@onPreviewKeyEvent false
                }
                val code = RemoteKeyMapper.mapComposeKeyToMacVk(ev.key) ?: return@onPreviewKeyEvent false
                var hwMods = modifiers
                if (ev.isShiftPressed) hwMods = hwMods or 2
                if (ev.isCtrlPressed) hwMods = hwMods or 4
                if (ev.isAltPressed) hwMods = hwMods or 8
                if (ev.isMetaPressed) hwMods = hwMods or 16
                model.sendKey(code, if (down) hwMods else 0, down)
                true
            },
    )
}

object RemoteKeyMapper {
    fun mapComposeKeyToMacVk(key: Key): Int? = when (key) {
        Key.Enter, Key.NumPadEnter -> 36
        Key.Tab -> 48
        Key.Spacebar -> 49
        Key.Backspace -> 51
        Key.Escape -> 53
        Key.Delete -> 117
        Key.DirectionLeft -> 123
        Key.DirectionRight -> 124
        Key.DirectionDown -> 125
        Key.DirectionUp -> 126
        Key.MoveHome -> 115
        Key.MoveEnd -> 119
        Key.PageUp -> 116
        Key.PageDown -> 121
        Key.F1 -> 122; Key.F2 -> 120; Key.F3 -> 99; Key.F4 -> 118
        Key.F5 -> 96; Key.F6 -> 97; Key.F7 -> 98; Key.F8 -> 100
        Key.F9 -> 101; Key.F10 -> 109; Key.F11 -> 103; Key.F12 -> 111
        else -> null
    }

    fun macVkForAscii(ch: Char): Pair<Int, Boolean>? {
        val shifted = ch.isUpperCase()
        val code = when (ch.lowercaseChar()) {
            'a' -> 0; 's' -> 1; 'd' -> 2; 'f' -> 3; 'h' -> 4; 'g' -> 5
            'z' -> 6; 'x' -> 7; 'c' -> 8; 'v' -> 9; 'b' -> 11; 'q' -> 12
            'w' -> 13; 'e' -> 14; 'r' -> 15; 'y' -> 16; 't' -> 17; '1' -> 18
            '2' -> 19; '3' -> 20; '4' -> 21; '6' -> 22; '5' -> 23; '=' -> 24
            '9' -> 25; '7' -> 26; '-' -> 27; '8' -> 28; '0' -> 29; ']' -> 30
            'o' -> 31; 'u' -> 32; '[' -> 33; 'i' -> 34; 'p' -> 35; 'l' -> 37
            'j' -> 38; '\'' -> 39; 'k' -> 40; ';' -> 41; '\\' -> 42; ',' -> 43
            '/' -> 44; 'n' -> 45; 'm' -> 46; '.' -> 47; ' ' -> 49; '`' -> 50
            else -> return null
        }
        return code to shifted
    }
}
