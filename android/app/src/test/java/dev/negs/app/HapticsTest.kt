package dev.negs.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class HapticsTest {
    @Test
    fun sliderDetentFiresWhenCrossingOrLandingOnDefault() {
        val tracker = SliderHapticTracker(min = -5.0, max = 5.0, step = 0.1, detent = 0.0)
        tracker.sync(-0.5)
        assertEquals(HapticKind.Detent, tracker.onValue(0.0, nowMs = 100L))
        // Staying at detent must not re-fire.
        assertNull(tracker.onValue(0.0, nowMs = 200L))
        // Jumping directly across detent also fires Detent.
        assertEquals(HapticKind.StepTick, tracker.onValue(0.5, nowMs = 250L))
        assertEquals(HapticKind.Detent, tracker.onValue(-0.4, nowMs = 300L))
    }

    @Test
    fun sliderFiresDetentOnceAtEndpoints() {
        val tracker = SliderHapticTracker(min = 0.0, max = 2.0, step = 0.05, detent = 1.0)
        tracker.sync(1.9)
        assertEquals(HapticKind.Detent, tracker.onValue(2.0, nowMs = 100L))
        assertNull(tracker.onValue(2.0, nowMs = 200L))
        tracker.sync(0.1)
        assertEquals(HapticKind.Detent, tracker.onValue(0.0, nowMs = 300L))
    }

    @Test
    fun sliderRateLimitsAndQuantizesFineTicks() {
        val tracker = SliderHapticTracker(min = 0.0, max = 1.0, step = 0.01, detent = null, minTickIntervalMs = 30L)
        tracker.sync(0.10)
        // Small movement within the same 1/25 bucket (0.04) stays quiet.
        assertNull(tracker.onValue(0.11, nowMs = 100L))
        // Crossing into the next bucket fires StepTick.
        assertEquals(HapticKind.StepTick, tracker.onValue(0.16, nowMs = 100L))
        // Too soon after the previous tick -> suppressed.
        assertNull(tracker.onValue(0.25, nowMs = 110L))
        // After interval elapses -> fires again.
        assertEquals(HapticKind.StepTick, tracker.onValue(0.32, nowMs = 140L))
    }

    @Test
    fun dialDetentsAtZeroAndMajorMarks() {
        val tracker = DialHapticTracker(stepDeg = 1.0, majorEveryDeg = 15.0, minTickIntervalMs = 20L)
        tracker.sync(-0.8)
        assertEquals(HapticKind.Detent, tracker.onAngle(0.0, nowMs = 100L))
        assertEquals(HapticKind.StepTick, tracker.onAngle(1.2, nowMs = 130L))
        // Rate-limited within 20 ms.
        assertNull(tracker.onAngle(2.2, nowMs = 140L))
        assertEquals(HapticKind.StepTick, tracker.onAngle(3.2, nowMs = 160L))
        tracker.sync(14.6)
        assertEquals(HapticKind.Detent, tracker.onAngle(15.1, nowMs = 200L))
        tracker.sync(-14.6)
        assertEquals(HapticKind.Detent, tracker.onAngle(-15.2, nowMs = 250L))
    }
}
