package com.alkinum.removent

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.unit.IntSize
import com.alkinum.removent.ui.NormalizedCoordinateHelper
import com.alkinum.removent.ui.RemoteCanvasMath
import com.alkinum.removent.ui.RemoteKeyMapper
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CoordinateMappingTest {
    @Test
    fun normalizedBoundsClampAndScaleAccurately() {
        assertEquals(0 to 0, NormalizedCoordinateHelper.normalizePoint(-10f, -5f, 1080f, 2400f))
        assertEquals(65535 to 65535, NormalizedCoordinateHelper.normalizePoint(1200f, 2500f, 1080f, 2400f))
        assertEquals(0 to 0, NormalizedCoordinateHelper.normalizePoint(100f, 100f, 0f, 2400f))
        val (midX, midY) = NormalizedCoordinateHelper.normalizePoint(540f, 1200f, 1080f, 2400f)
        assertEquals(32767, midX)
        assertEquals(32767, midY)
    }

    @Test
    fun fittedRectPreservesAspectRatioAndClampsPan() {
        val rect = RemoteCanvasMath.computeFittedRect(
            canvasSize = IntSize(1000, 500),
            frameW = 1920,
            frameH = 1080,
            zoom = 1f,
            pan = Offset.Zero,
        )
        assertEquals(55.56f, rect.left, 0.05f)
        assertEquals(0f, rect.top, 0.01f)
        assertEquals(888.89f, rect.width, 0.05f)
        assertEquals(500f, rect.height, 0.05f)

        val panned = RemoteCanvasMath.computeFittedRect(
            canvasSize = IntSize(1000, 500),
            frameW = 1920,
            frameH = 1080,
            zoom = 2f,
            pan = Offset(40f, -25f),
        )
        assertEquals(1777.78f, panned.width, 0.1f)
        assertEquals(1000f, panned.height, 0.1f)

        assertEquals(
            Offset.Zero,
            RemoteCanvasMath.clampPan(Offset(100f, 100f), IntSize(1000, 500), 1920, 1080, zoom = 1f),
        )
        val clamped = RemoteCanvasMath.clampPan(
            pan = Offset(5000f, -5000f),
            canvasSize = IntSize(1000, 500),
            frameW = 1920,
            frameH = 1080,
            zoom = 2f,
        )
        assertEquals(538.89f, clamped.x, 0.1f)
        assertEquals(-325f, clamped.y, 0.1f)
    }

    @Test
    fun uncoveredTypingAreaAndKeyMapperBehaveAsExpected() {
        val visible = RemoteCanvasMath.uncoveredTypingArea(IntSize(1080, 2400), keyboardHeightPx = 900f)
        assertEquals(0f, visible.left, 0.01f)
        assertEquals(0f, visible.top, 0.01f)
        assertEquals(1080f, visible.right, 0.01f)
        assertEquals(1500f, visible.bottom, 0.01f)

        val minVisible = RemoteCanvasMath.uncoveredTypingArea(IntSize(1080, 2400), keyboardHeightPx = 2300f)
        assertEquals(480f, minVisible.bottom, 0.01f)

        assertEquals(0 to false, RemoteKeyMapper.macVkForAscii('a'))
        assertEquals(0 to true, RemoteKeyMapper.macVkForAscii('A'))
        assertEquals(49 to false, RemoteKeyMapper.macVkForAscii(' '))
        assertNull(RemoteKeyMapper.macVkForAscii('中'))

        assertEquals(36, RemoteKeyMapper.mapComposeKeyToMacVk(Key.Enter))
        assertEquals(53, RemoteKeyMapper.mapComposeKeyToMacVk(Key.Escape))
        assertEquals(122, RemoteKeyMapper.mapComposeKeyToMacVk(Key.F1))
    }
}
