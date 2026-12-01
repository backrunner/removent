package com.alkinum.removent.ui

import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.BasicTextField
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
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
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
                        val code = macVkForAscii(typed[0])
                        if (code != null) {
                            model.sendKey(code, modifiers, true)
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
                val code = mapComposeKeyToMacVk(ev.key) ?: return@onPreviewKeyEvent false
                model.sendKey(code, if (down) modifiers else 0, down)
                true
            },
    )
}

private fun mapComposeKeyToMacVk(key: Key): Int? = when (key) {
    Key.Enter, Key.NumPadEnter -> 36
    Key.Tab -> 48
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
    else -> null
}

private fun macVkForAscii(ch: Char): Int? = when (ch.lowercaseChar()) {
    'a' -> 0; 's' -> 1; 'd' -> 2; 'f' -> 3; 'h' -> 4; 'g' -> 5
    'z' -> 6; 'x' -> 7; 'c' -> 8; 'v' -> 9; 'b' -> 11; 'q' -> 12
    'w' -> 13; 'e' -> 14; 'r' -> 15; 'y' -> 16; 't' -> 17; '1' -> 18
    '2' -> 19; '3' -> 20; '4' -> 21; '6' -> 22; '5' -> 23; '9' -> 25
    '7' -> 26; '8' -> 28; '0' -> 29; 'o' -> 31; 'u' -> 32; 'i' -> 34
    'p' -> 35; 'l' -> 37; 'j' -> 38; 'k' -> 40; 'n' -> 45; 'm' -> 46
    ' ' -> 49
    else -> null
}
