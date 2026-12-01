package com.alkinum.removent

import com.alkinum.removent.ui.NormalizedCoordinateHelper
import org.junit.Assert.assertEquals
import org.junit.Test

class CoordinateMappingTest {
    @Test
    fun normalizedBoundsClampAndScaleAccurately() {
        assertEquals(0 to 0, NormalizedCoordinateHelper.normalizePoint(-10f, -5f, 1080f, 2400f))
        assertEquals(65535 to 65535, NormalizedCoordinateHelper.normalizePoint(1200f, 2500f, 1080f, 2400f))
        val (midX, midY) = NormalizedCoordinateHelper.normalizePoint(540f, 1200f, 1080f, 2400f)
        assertEquals(32767, midX)
        assertEquals(32767, midY)
    }
}
