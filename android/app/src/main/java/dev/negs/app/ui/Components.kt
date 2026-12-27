package dev.negs.app.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.LumaWaveform
import dev.negs.app.RgbHistogram
import dev.negs.app.ScopeMode
import dev.negs.app.ToneCurveData
import dev.negs.app.tr
import kotlin.math.abs

/**
 * Compact darkroom thin slider: 2.5 dp hairline track, crisp surface-centred
 * ring thumb, accent highlight only along the active span (from zero/detent when
 * bipolar) and while dragging.
 */
@Composable
fun NegsSlider(
    value: Float,
    valueRange: ClosedFloatingPointRange<Float>,
    onValueChange: (Float) -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    onValueChangeFinished: (() -> Unit)? = null,
    neutralValue: Float? = null,
    valueLabel: String? = null,
) {
    val span = (valueRange.endInclusive - valueRange.start).coerceAtLeast(1e-6f)
    val fraction = ((value - valueRange.start) / span).coerceIn(0f, 1f)
    val neutralFrac = neutralValue?.let { ((it - valueRange.start) / span).coerceIn(0f, 1f) }
        ?: if (valueRange.start < 0f && valueRange.endInclusive > 0f) (-valueRange.start / span).coerceIn(0f, 1f) else null

    val latestChange by rememberUpdatedState(onValueChange)
    val latestDone by rememberUpdatedState(onValueChangeFinished)
    val latestEnabled by rememberUpdatedState(enabled)
    val haptics = LocalHapticFeedback.current
    var dragging by remember { mutableStateOf(false) }
    var trackWidth by remember { mutableFloatStateOf(1f) }
    var wasAtRest by remember { mutableStateOf(neutralFrac != null && abs(fraction - neutralFrac) < 0.012f) }
    val thumbScale by animateFloatAsState(
        targetValue = if (dragging) 1.24f else 1f,
        animationSpec = spring(dampingRatio = 0.65f, stiffness = Spring.StiffnessMedium),
        label = "sliderThumbScale",
    )
    val haloAlpha by animateFloatAsState(
        targetValue = if (dragging) 0.22f else 0f,
        animationSpec = tween(160),
        label = "sliderHaloAlpha",
    )
    val bubbleAlpha by animateFloatAsState(
        targetValue = if (dragging && valueLabel != null) 1f else 0f,
        animationSpec = tween(140),
        label = "sliderBubbleAlpha",
    )
    val thumbRadiusDp = 7.dp
    val bubbleTextPaint = remember {
        android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG).apply {
            textAlign = android.graphics.Paint.Align.CENTER
            typeface = android.graphics.Typeface.create(android.graphics.Typeface.DEFAULT, android.graphics.Typeface.BOLD)
            fontFeatureSettings = "tnum"
        }
    }
    val bubbleBgPaint = remember { android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG) }

    fun updateAt(x: Float) {
        val pad = 10f
        val usable = (trackWidth - pad * 2f).coerceAtLeast(1f)
        val f = ((x - pad) / usable).coerceIn(0f, 1f)
        val atRestNow = neutralFrac != null && abs(f - neutralFrac) < 0.012f
        if (atRestNow && !wasAtRest) {
            haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
        }
        wasAtRest = atRestNow
        latestChange(valueRange.start + f * span)
    }

    Box(
        modifier
            .fillMaxWidth()
            .height(32.dp)
            .alpha(if (enabled) 1f else 0.4f)
            .onSizeChanged { trackWidth = it.width.toFloat().coerceAtLeast(1f) }
            .semantics {
                progressBarRangeInfo = ProgressBarRangeInfo(value, valueRange)
                setProgress { target ->
                    if (!latestEnabled) false else {
                        latestChange(target.coerceIn(valueRange.start, valueRange.endInclusive))
                        latestDone?.invoke()
                        true
                    }
                }
            }
            .pointerInput(valueRange, enabled) {
                if (!enabled) return@pointerInput
                detectTapGestures { offset ->
                    updateAt(offset.x)
                    latestDone?.invoke()
                }
            }
            .pointerInput(valueRange, enabled) {
                if (!enabled) return@pointerInput
                detectHorizontalDragGestures(
                    onDragStart = { offset ->
                        dragging = true
                        updateAt(offset.x)
                    },
                    onDragEnd = {
                        dragging = false
                        latestDone?.invoke()
                    },
                    onDragCancel = {
                        dragging = false
                        latestDone?.invoke()
                    },
                    onHorizontalDrag = { change, _ ->
                        change.consume()
                        updateAt(change.position.x)
                    },
                )
            },
    ) {
        Canvas(Modifier.fillMaxSize()) {
            val pad = 10.dp.toPx()
            val cy = size.height * 0.5f
            val trackH = 2.5.dp.toPx()
            val usable = (size.width - pad * 2f).coerceAtLeast(1f)
            val thumbX = pad + fraction * usable
            val atRest = neutralFrac != null && abs(fraction - neutralFrac) < 0.008f

            // Hairline inactive track
            drawRoundRect(
                color = Palette.line,
                topLeft = Offset(pad, cy - trackH * 0.5f),
                size = Size(usable, trackH),
                cornerRadius = CornerRadius(trackH, trackH),
            )

            // Active span: from zero/neutral detent when bipolar, else from left edge.
            val anchorX = if (neutralFrac != null) pad + neutralFrac * usable else pad
            val activeLeft = minOf(anchorX, thumbX)
            val activeWidth = abs(thumbX - anchorX)
            if (activeWidth > 0.5f) {
                drawRoundRect(
                    color = if (dragging || !atRest) Palette.accent else Palette.muted,
                    topLeft = Offset(activeLeft, cy - trackH * 0.5f),
                    size = Size(activeWidth, trackH),
                    cornerRadius = CornerRadius(trackH, trackH),
                )
            }

            // Subtle neutral detent tick
            if (neutralFrac != null) {
                val nx = pad + neutralFrac * usable
                drawCircle(color = Palette.faint.copy(alpha = 0.7f), radius = 1.6.dp.toPx(), center = Offset(nx, cy))
            }

            // Ring thumb with spring scale + subtle tactile focus halo while dragging
            val r = thumbRadiusDp.toPx() * thumbScale
            if (haloAlpha > 0.01f) {
                drawCircle(color = Palette.accent.copy(alpha = haloAlpha), radius = r * 1.9f, center = Offset(thumbX, cy))
            }
            drawCircle(color = Palette.panel, radius = r, center = Offset(thumbX, cy))
            drawCircle(
                color = if (dragging) Palette.accent else if (!atRest) Palette.fg else Palette.muted,
                radius = r,
                center = Offset(thumbX, cy),
                style = Stroke(width = if (dragging) 2.dp.toPx() else 1.5.dp.toPx()),
            )
            if (atRest && !dragging) {
                drawCircle(color = Palette.accent, radius = 2.dp.toPx(), center = Offset(thumbX, cy))
            }
            // Floating numeric readout pill above active thumb while dragging
            if (bubbleAlpha > 0.02f && valueLabel != null) {
                val textPx = 11.sp.toPx()
                bubbleTextPaint.textSize = textPx
                val textW = bubbleTextPaint.measureText(valueLabel)
                val pillW = (textW + 14.dp.toPx()).coerceAtLeast(36.dp.toPx())
                val pillH = 20.dp.toPx()
                val bx = thumbX.coerceIn(pillW * 0.5f, size.width - pillW * 0.5f)
                val by = cy - r - 8.dp.toPx() - pillH
                bubbleBgPaint.color = Palette.fg.copy(alpha = bubbleAlpha).toArgb()
                bubbleTextPaint.color = Palette.bg.copy(alpha = bubbleAlpha).toArgb()
                val rect = android.graphics.RectF(bx - pillW * 0.5f, by, bx + pillW * 0.5f, by + pillH)
                drawContext.canvas.nativeCanvas.drawRoundRect(rect, pillH * 0.5f, pillH * 0.5f, bubbleBgPaint)
                val fm = bubbleTextPaint.fontMetrics
                val baseline = rect.centerY() - (fm.ascent + fm.descent) * 0.5f
                drawContext.canvas.nativeCanvas.drawText(valueLabel, bx, baseline, bubbleTextPaint)
            }
        }
    }
}

/** Refined machined button cap chip: subtle top sheen, gentle haptic detent. */
@Composable
fun OutlinedChoiceChip(
    label: String,
    selected: Boolean,
    enabled: Boolean = true,
    swatch: Color? = null,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val haptics = LocalHapticFeedback.current
    val bgTop by animateColorAsState(
        if (selected) Palette.accent.copy(alpha = 0.22f) else Color(0xFF28282D),
        tween(150),
        label = "chipTop",
    )
    val bgBottom by animateColorAsState(
        if (selected) Palette.accent.copy(alpha = 0.12f) else Color(0xFF1F1F23),
        tween(150),
        label = "chipBottom",
    )
    val rim by animateColorAsState(
        if (selected) Palette.accent.copy(alpha = 0.65f) else Color.White.copy(alpha = 0.10f),
        tween(150),
        label = "chipRim",
    )
    Row(
        modifier
            .clip(RoundedCornerShape(10.dp))
            .background(Brush.verticalGradient(0f to bgTop, 1f to bgBottom))
            .border(0.8.dp, rim, RoundedCornerShape(10.dp))
            .clickable(enabled = enabled) {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onClick()
            }
            .padding(horizontal = 12.dp, vertical = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (swatch != null) {
            Box(Modifier.size(10.dp).clip(CircleShape).background(swatch))
            Spacer(Modifier.width(6.dp))
        }
        Text(
            label,
            fontSize = 12.sp,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
            color = if (!enabled) Palette.faint else if (selected) Palette.fg else Palette.muted,
            maxLines = 1,
        )
    }
}

/** Compact tactile darkroom toggle with detent haptic replacing oversized M3 switches. */
@Composable
fun NegsSwitch(
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    val haptics = LocalHapticFeedback.current
    val trackColor by animateColorAsState(
        targetValue = if (checked) Palette.accent else Palette.well,
        animationSpec = tween(170),
        label = "switchTrack",
    )
    val borderColor by animateColorAsState(
        targetValue = if (checked) Palette.accent else Palette.line,
        animationSpec = tween(170),
        label = "switchBorder",
    )
    val thumbColor by animateColorAsState(
        targetValue = if (checked) Palette.bg else Palette.muted,
        animationSpec = tween(170),
        label = "switchThumb",
    )
    val knobBias by animateFloatAsState(
        targetValue = if (checked) 1f else 0f,
        animationSpec = spring(dampingRatio = 0.72f, stiffness = Spring.StiffnessMedium),
        label = "switchKnob",
    )
    Box(
        modifier
            .alpha(if (enabled) 1f else 0.4f)
            .clip(RoundedCornerShape(16.dp))
            .clickable(enabled = enabled) {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                onCheckedChange(!checked)
            }
            .padding(vertical = 6.dp, horizontal = 2.dp),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier
                .size(width = 40.dp, height = 22.dp)
                .clip(CircleShape)
                .background(trackColor)
                .border(1.dp, borderColor, CircleShape)
                .padding(3.dp),
        ) {
            Canvas(Modifier.fillMaxSize()) {
                val r = size.height * 0.5f
                val cx = r + knobBias * (size.width - size.height)
                drawCircle(color = thumbColor, radius = r, center = Offset(cx, r))
            }
        }
    }
}

/**
 * Tactile analog sliding shutter switch supporting tap or horizontal thumb drag
 * with spring detent animation, machined carriage sheen, and haptic ticks.
 */
@Composable
fun SegmentedRail(
    items: List<Pair<String, String>>,
    selectedId: String,
    modifier: Modifier = Modifier,
    onSelect: (String) -> Unit,
) {
    if (items.isEmpty()) return
    val haptics = LocalHapticFeedback.current
    val count = items.size
    val selectedIndex = items.indexOfFirst { it.first == selectedId }.coerceAtLeast(0)
    var widthPx by remember { mutableFloatStateOf(1f) }
    var dragIndex by remember { mutableStateOf<Float?>(null) }
    var lastDetent by remember { mutableStateOf(selectedIndex) }
    val latestItems by rememberUpdatedState(items)
    val latestOnSelect by rememberUpdatedState(onSelect)
    val latestSelectedIndex by rememberUpdatedState(selectedIndex)

    val animatedIndex by animateFloatAsState(
        targetValue = dragIndex ?: selectedIndex.toFloat(),
        animationSpec = if (dragIndex != null) {
            spring(dampingRatio = 1f, stiffness = Spring.StiffnessHigh)
        } else {
            spring(dampingRatio = 0.72f, stiffness = Spring.StiffnessMediumLow)
        },
        label = "shutterSlide",
    )

    Box(
        modifier
            .fillMaxWidth()
            .height(42.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(Palette.well)
            .border(0.8.dp, Palette.line, RoundedCornerShape(12.dp))
            .padding(3.dp)
            .onSizeChanged { widthPx = it.width.toFloat().coerceAtLeast(1f) }
            .pointerInput(count) {
                detectTapGestures { offset ->
                    val slotW = widthPx / count.toFloat()
                    val idx = (offset.x / slotW).toInt().coerceIn(0, count - 1)
                    if (idx != latestSelectedIndex) {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        latestOnSelect(latestItems[idx].first)
                    }
                }
            }
            .pointerInput(count) {
                detectHorizontalDragGestures(
                    onDragStart = { offset ->
                        val slotW = widthPx / count.toFloat()
                        val raw = (offset.x / slotW - 0.5f).coerceIn(0f, (count - 1).toFloat())
                        dragIndex = raw
                        lastDetent = kotlin.math.round(raw).toInt().coerceIn(0, count - 1)
                    },
                    onDragEnd = {
                        val finalIdx = kotlin.math.round(dragIndex ?: latestSelectedIndex.toFloat()).toInt().coerceIn(0, count - 1)
                        dragIndex = null
                        if (finalIdx != latestSelectedIndex) {
                            latestOnSelect(latestItems[finalIdx].first)
                        }
                    },
                    onDragCancel = { dragIndex = null },
                    onHorizontalDrag = { change, _ ->
                        change.consume()
                        val slotW = widthPx / count.toFloat()
                        val raw = (change.position.x / slotW - 0.5f).coerceIn(0f, (count - 1).toFloat())
                        dragIndex = raw
                        val detent = kotlin.math.round(raw).toInt().coerceIn(0, count - 1)
                        if (detent != lastDetent) {
                            lastDetent = detent
                            haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                            latestOnSelect(latestItems[detent].first)
                        }
                    },
                )
            },
    ) {
        // Sliding machined shutter carriage
        Canvas(Modifier.fillMaxSize()) {
            val slotW = size.width / count.toFloat()
            val left = animatedIndex * slotW
            val cr = CornerRadius(9.dp.toPx(), 9.dp.toPx())
            drawRoundRect(
                brush = Brush.verticalGradient(
                    0f to Color(0xFF2E2E34),
                    1f to Color(0xFF212126),
                    startY = 0f,
                    endY = size.height,
                ),
                topLeft = Offset(left, 0f),
                size = Size(slotW, size.height),
                cornerRadius = cr,
            )
            // Subtle machined top highlight rim
            drawRoundRect(
                color = Color.White.copy(alpha = 0.13f),
                topLeft = Offset(left + 0.5.dp.toPx(), 0.5.dp.toPx()),
                size = Size(slotW - 1.dp.toPx(), size.height - 1.dp.toPx()),
                cornerRadius = cr,
                style = Stroke(width = 0.8.dp.toPx()),
            )
            // Signature amber shutter detent indicator bar along bottom edge
            val pipW = 16.dp.toPx().coerceAtMost(slotW * 0.4f)
            val pipH = 2.dp.toPx()
            drawRoundRect(
                color = Palette.accent.copy(alpha = 0.90f),
                topLeft = Offset(left + (slotW - pipW) * 0.5f, size.height - pipH - 3.dp.toPx()),
                size = Size(pipW, pipH),
                cornerRadius = CornerRadius(pipH, pipH),
            )
        }
        Row(Modifier.fillMaxSize(), verticalAlignment = Alignment.CenterVertically) {
            items.forEachIndexed { idx, (_, label) ->
                val active = idx == (dragIndex?.let { kotlin.math.round(it).toInt().coerceIn(0, count - 1) } ?: selectedIndex)
                val fgColor by animateColorAsState(if (active) Palette.fg else Palette.muted, tween(140), label = "railFg")
                Box(
                    Modifier.weight(1f).fillMaxSize().padding(bottom = 3.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        label,
                        fontSize = 12.sp,
                        fontWeight = if (active) FontWeight.SemiBold else FontWeight.Normal,
                        letterSpacing = 0.2.sp,
                        color = fgColor,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

/** Sleek compact segmented toggle for two-way tool switching (e.g. Heal | Dodge & Burn). */
@Composable
fun SegmentedToggle(
    firstLabel: String,
    secondLabel: String,
    firstSelected: Boolean,
    modifier: Modifier = Modifier,
    onSelectFirst: () -> Unit,
    onSelectSecond: () -> Unit,
) {
    SegmentedRail(
        items = listOf("a" to firstLabel, "b" to secondLabel),
        selectedId = if (firstSelected) "a" else "b",
        modifier = modifier,
        onSelect = { if (it == "a") onSelectFirst() else onSelectSecond() },
    )
}

/** Toggleable floating scope overlay cycling between RGB Histogram and Luminance Waveform. */
@Composable
fun ScopeOverlay(
    mode: ScopeMode,
    histogram: RgbHistogram?,
    waveform: LumaWaveform?,
    onToggleMode: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val shape = RoundedCornerShape(8.dp)
    Column(
        modifier
            .size(width = 104.dp, height = 42.dp)
            .clip(shape)
            .background(Palette.well.copy(alpha = 0.92f))
            .border(0.7.dp, Palette.line, shape)
            .clickable(onClick = onToggleMode)
            .padding(horizontal = 6.dp, vertical = 3.dp),
    ) {
        Row(
            Modifier.fillMaxWidth().padding(bottom = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                tr(if (mode == ScopeMode.Histogram) "RGB" else "WAVE"),
                style = NegsType.edgePrint,
                fontSize = 9.sp,
                color = Palette.muted,
            )
        }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            when (mode) {
                ScopeMode.Histogram -> {
                    if (histogram != null) {
                        HistogramOverlayContent(histogram, Modifier.fillMaxSize())
                    }
                }
                ScopeMode.Waveform -> {
                    if (waveform != null) {
                        WaveformCanvas(waveform, Modifier.fillMaxSize())
                    }
                }
            }
        }
    }
}

@Composable
private fun HistogramOverlayContent(histogram: RgbHistogram, modifier: Modifier) {
    Canvas(modifier) {
        val strokePx = 1.dp.toPx()
        drawScopeChannel(histogram.red, Color(0xFFE85D55), 0.32f, 0.85f, strokePx)
        drawScopeChannel(histogram.green, Color(0xFF62C370), 0.32f, 0.85f, strokePx)
        drawScopeChannel(histogram.blue, Color(0xFF5C9CE6), 0.32f, 0.85f, strokePx)
        drawScopeChannel(histogram.luma, Palette.fg, 0f, 0.45f, 0.8.dp.toPx())
    }
}

private fun DrawScope.drawScopeChannel(
    bins: FloatArray,
    color: Color,
    fillAlpha: Float,
    strokeAlpha: Float,
    strokeWidth: Float,
) {
    if (bins.size < 2 || size.width <= 0f || size.height <= 0f) return
    val n = bins.size
    val w = size.width
    val h = size.height
    val stepX = w / (n - 1).toFloat()
    fun yOf(i: Int): Float = h * (1f - bins[i].coerceIn(0f, 1f))
    val path = Path().apply {
        moveTo(0f, yOf(0))
        var px = 0f
        var py = yOf(0)
        for (i in 1 until n) {
            val x = i * stepX
            val y = yOf(i)
            quadraticTo(px, py, (px + x) * 0.5f, (py + y) * 0.5f)
            px = x
            py = y
        }
        lineTo(w, yOf(n - 1))
    }
    if (fillAlpha > 0f) {
        val fill = Path().apply { addPath(path); lineTo(w, h); lineTo(0f, h); close() }
        drawPath(fill, color.copy(alpha = fillAlpha))
    }
    drawPath(path, color.copy(alpha = strokeAlpha), style = Stroke(strokeWidth, cap = StrokeCap.Round, join = StrokeJoin.Round))
}

@Composable
private fun WaveformCanvas(waveform: LumaWaveform, modifier: Modifier) {
    Canvas(modifier) {
        val cw = size.width / waveform.columns.toFloat()
        val ch = size.height / waveform.rows.toFloat()
        // Subtle 25 / 50 / 75% graticule lines
        for (f in listOf(0.25f, 0.5f, 0.75f)) {
            val y = size.height * f
            drawLine(Palette.line.copy(alpha = 0.7f), Offset(0f, y), Offset(size.width, y), strokeWidth = 0.5.dp.toPx())
        }
        for (r in 0 until waveform.rows) {
            val rowOff = r * waveform.columns
            val y = r * ch
            for (c in 0 until waveform.columns) {
                val v = waveform.density[rowOff + c]
                if (v > 0.05f) {
                    drawRect(
                        color = Palette.accent.copy(alpha = (v * 0.9f).coerceIn(0.08f, 0.95f)),
                        topLeft = Offset(c * cw, y),
                        size = Size(cw.coerceAtLeast(1f), ch.coerceAtLeast(1f)),
                    )
                }
            }
        }
    }
}

/** Characteristic film → paper → output tone curve graph from `tone_curve`. */
@Composable
fun ToneCurveCard(curve: ToneCurveData?, modifier: Modifier = Modifier) {
    Column(modifier.fillMaxWidth().padding(horizontal = Space.lg, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(tr("Tone curve"), style = NegsType.sectionTitle, color = Palette.fg)
            Spacer(Modifier.weight(1f))
            if (curve != null) {
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    LegendDot(Palette.accent, tr("Film"))
                    LegendDot(Color(0xFF4DB4B8), tr("Paper"))
                    LegendDot(Palette.fg, tr("Output"))
                }
            }
        }
        Box(
            Modifier
                .fillMaxWidth()
                .height(92.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(Palette.well)
                .border(0.8.dp, Palette.hairline, RoundedCornerShape(10.dp))
                .padding(horizontal = 10.dp, vertical = 10.dp),
        ) {
            if (curve == null) {
                Text(
                    tr("Open a photo to compute the tone curve"),
                    color = Palette.faint,
                    fontSize = 11.sp,
                    modifier = Modifier.align(Alignment.Center),
                )
            } else {
                Canvas(Modifier.fillMaxSize()) {
                    for (f in listOf(0.25f, 0.5f, 0.75f)) {
                        drawLine(Palette.line.copy(alpha = 0.7f), Offset(0f, size.height * f), Offset(size.width, size.height * f), 0.7.dp.toPx())
                        drawLine(Palette.line.copy(alpha = 0.7f), Offset(size.width * f, 0f), Offset(size.width * f, size.height), 0.7.dp.toPx())
                    }
                    // Diagonal reference
                    drawLine(Palette.faint.copy(alpha = 0.30f), Offset(0f, size.height), Offset(size.width, 0f), 0.7.dp.toPx())
                    drawScaledCurve(
                        curve.film,
                        curve.stopsMin.toFloat(),
                        curve.stopsMax.toFloat(),
                        Palette.accent.copy(alpha = 0.85f),
                        1.4.dp.toPx(),
                    )
                    drawScaledCurve(
                        curve.paper,
                        -2.5f,
                        2.5f,
                        Color(0xFF4DB4B8).copy(alpha = 0.85f),
                        1.4.dp.toPx(),
                    )
                    drawScaledCurve(curve.rgb, 0f, 1f, Palette.fg, 1.9.dp.toPx(), fillUnder = true)
                }
            }
        }
    }
}

@Composable
private fun LegendDot(color: Color, label: String) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        Box(Modifier.size(5.dp).clip(CircleShape).background(color))
        Text(label.uppercase(), style = NegsType.edgePrint, fontSize = 9.sp, color = Palette.muted)
    }
}

private fun DrawScope.drawScaledCurve(
    samples: FloatArray,
    minVal: Float,
    maxVal: Float,
    color: Color,
    width: Float,
    fillUnder: Boolean = false,
) {
    if (samples.size < 2) return
    val span = (maxVal - minVal).coerceAtLeast(1e-4f)
    val path = Path()
    for (i in samples.indices) {
        val x = i.toFloat() / (samples.size - 1).toFloat() * size.width
        val norm = ((samples[i] - minVal) / span).coerceIn(0f, 1f)
        val y = size.height * (1f - norm)
        if (i == 0) path.moveTo(x, y) else path.lineTo(x, y)
    }
    if (fillUnder) {
        val fill = Path().apply {
            addPath(path)
            lineTo(size.width, size.height)
            lineTo(0f, size.height)
            close()
        }
        drawPath(
            fill,
            brush = Brush.verticalGradient(
                0f to color.copy(alpha = 0.14f),
                1f to Color.Transparent,
            ),
        )
    }
    drawPath(path, color = color, style = Stroke(width, cap = StrokeCap.Round, join = StrokeJoin.Round))
}
