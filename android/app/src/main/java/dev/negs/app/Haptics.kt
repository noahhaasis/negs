package dev.negs.app

import android.os.Build
import android.view.HapticFeedbackConstants
import android.view.View
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalView
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.roundToLong

/**
 * Composition-local toggle controlling whether tactile haptics fire across the
 * editor. Driven by Settings › Haptic feedback.
 */
val LocalHapticsEnabled = staticCompositionLocalOf { true }

/** Semantic haptic effects mapped to modern Android feedback constants. */
enum class HapticKind {
    /** Crisp subtle click for buttons, chips, tabs, and stock switches. */
    Tick,
    /** Fine rotary tick for continuous sliders and dials. */
    StepTick,
    /** Stronger notch for default/zero detents, endpoints, and resets. */
    Detent,
    /** Switch turning on (API 34+ TOGGLE_ON). */
    ToggleOn,
    /** Switch turning off (API 34+ TOGGLE_OFF). */
    ToggleOff,
    /** Grabbing a crop handle or zooming into a photo (API 30+ GESTURE_START). */
    GestureStart,
    /** Releasing a crop handle or snapping back to 1× (API 30+ GESTURE_END). */
    GestureEnd,
    /** Opening a long-press context menu. */
    LongPress,
    /** Completed export, preset saved, or crop applied (API 30+ CONFIRM). */
    Confirm,
    /** Error or rejected action (API 30+ REJECT). */
    Reject,
}

/**
 * Thin wrapper around `View.performHapticFeedback`. Requires no `VIBRATE`
 * permission and respects the user's system touch-feedback setting.
 */
object Haptics {
    fun perform(view: View, kind: HapticKind, enabled: Boolean = true) {
        if (!enabled) return
        val constant = when (kind) {
            HapticKind.Tick -> HapticFeedbackConstants.CLOCK_TICK
            HapticKind.StepTick -> if (Build.VERSION.SDK_INT >= 34) {
                HapticFeedbackConstants.SEGMENT_FREQUENT_TICK
            } else {
                HapticFeedbackConstants.CLOCK_TICK
            }
            HapticKind.Detent -> if (Build.VERSION.SDK_INT >= 34) {
                HapticFeedbackConstants.SEGMENT_TICK
            } else {
                HapticFeedbackConstants.CONTEXT_CLICK
            }
            HapticKind.ToggleOn -> if (Build.VERSION.SDK_INT >= 34) {
                HapticFeedbackConstants.TOGGLE_ON
            } else {
                HapticFeedbackConstants.CLOCK_TICK
            }
            HapticKind.ToggleOff -> if (Build.VERSION.SDK_INT >= 34) {
                HapticFeedbackConstants.TOGGLE_OFF
            } else {
                HapticFeedbackConstants.CLOCK_TICK
            }
            HapticKind.GestureStart -> if (Build.VERSION.SDK_INT >= 30) {
                HapticFeedbackConstants.GESTURE_START
            } else {
                HapticFeedbackConstants.CLOCK_TICK
            }
            HapticKind.GestureEnd -> if (Build.VERSION.SDK_INT >= 30) {
                HapticFeedbackConstants.GESTURE_END
            } else {
                HapticFeedbackConstants.CLOCK_TICK
            }
            HapticKind.LongPress -> HapticFeedbackConstants.LONG_PRESS
            HapticKind.Confirm -> if (Build.VERSION.SDK_INT >= 30) {
                HapticFeedbackConstants.CONFIRM
            } else {
                HapticFeedbackConstants.CONTEXT_CLICK
            }
            HapticKind.Reject -> if (Build.VERSION.SDK_INT >= 30) {
                HapticFeedbackConstants.REJECT
            } else {
                HapticFeedbackConstants.LONG_PRESS
            }
        }
        view.performHapticFeedback(constant)
    }
}

/** Returns a stable callback firing semantic haptics respecting [LocalHapticsEnabled]. */
@Composable
fun rememberHaptics(): (HapticKind) -> Unit {
    val view = LocalView.current
    val enabled = LocalHapticsEnabled.current
    return remember(view, enabled) {
        { kind -> Haptics.perform(view, kind, enabled) }
    }
}

/**
 * Pure JVM tracker converting continuous slider drags into crisp quantized
 * ticks, default/zero detents, and endpoint stops without buzzing.
 */
class SliderHapticTracker(
    private val min: Double,
    private val max: Double,
    private val step: Double,
    private val detent: Double? = null,
    private val minTickIntervalMs: Long = 28L,
) {
    private val safeStep = step.coerceAtLeast(1e-9)
    private val bucketSize = maxOf(safeStep, (max - min).coerceAtLeast(1e-9) / 25.0)
    private val eps = safeStep * 0.25

    private var lastValue: Double? = null
    private var lastBucket: Long? = null
    private var lastTickMs: Long = Long.MIN_VALUE / 4

    private fun bucket(value: Double): Long = ((value - min) / bucketSize).roundToLong()

    fun sync(value: Double) {
        lastValue = value
        lastBucket = bucket(value)
    }

    fun onValue(value: Double, nowMs: Long): HapticKind? {
        val prev = lastValue
        val nextBucket = bucket(value)
        if (prev == null) {
            lastValue = value
            lastBucket = nextBucket
            return null
        }
        if (abs(value - prev) <= 1e-9) return null

        val prevBucket = lastBucket
        lastValue = value
        lastBucket = nextBucket

        // Prominent detent when crossing or landing on the default/zero value.
        if (detent != null && detent in min..max) {
            val prevDist = abs(prev - detent)
            val nextDist = abs(value - detent)
            val landed = nextDist <= eps && prevDist > eps
            val crossed = (prev < detent - eps && value > detent + eps) ||
                (prev > detent + eps && value < detent - eps)
            if (landed || crossed) {
                lastTickMs = nowMs
                return HapticKind.Detent
            }
        }

        // Endpoint stops.
        val hitMin = value <= min + 1e-9 && prev > min + eps
        val hitMax = value >= max - 1e-9 && prev < max - eps
        if (hitMin || hitMax) {
            lastTickMs = nowMs
            return HapticKind.Detent
        }

        // Rate-limited step tick across quantized buckets.
        if (nextBucket != prevBucket && nowMs - lastTickMs >= minTickIntervalMs) {
            lastTickMs = nowMs
            return HapticKind.StepTick
        }
        return null
    }
}

/**
 * Pure JVM tracker converting continuous straighten-dial angles into 1° rotary
 * ticks with stronger detents at 0° and every 15°.
 */
class DialHapticTracker(
    private val stepDeg: Double = 1.0,
    private val majorEveryDeg: Double = 15.0,
    private val minTickIntervalMs: Long = 22L,
) {
    private var lastAngle: Double? = null
    private var lastTickMs: Long = Long.MIN_VALUE / 4

    private fun indexOf(angle: Double, spacing: Double): Long = floor(angle / spacing + 1e-9).toLong()

    fun sync(angleDeg: Double) {
        lastAngle = angleDeg
    }

    fun onAngle(angleDeg: Double, nowMs: Long): HapticKind? {
        val prev = lastAngle
        if (prev == null) {
            lastAngle = angleDeg
            return null
        }
        if (abs(angleDeg - prev) <= 1e-9) return null
        lastAngle = angleDeg

        // 0° detent.
        val eps = 0.05
        val landedZero = abs(angleDeg) <= eps && abs(prev) > eps
        val crossedZero = (prev < -eps && angleDeg > eps) || (prev > eps && angleDeg < -eps)
        if (landedZero || crossedZero) {
            lastTickMs = nowMs
            return HapticKind.Detent
        }

        // Major angular marks (15°, 30°, 45°, -15°, ...).
        if (majorEveryDeg > 0.0 && indexOf(prev, majorEveryDeg) != indexOf(angleDeg, majorEveryDeg)) {
            lastTickMs = nowMs
            return HapticKind.Detent
        }

        // Single-degree ticks.
        if (indexOf(prev, stepDeg) != indexOf(angleDeg, stepDeg) && nowMs - lastTickMs >= minTickIntervalMs) {
            lastTickMs = nowMs
            return HapticKind.StepTick
        }
        return null
    }
}
