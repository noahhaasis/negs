package dev.negs.app.ui

import android.os.Build
import android.view.HapticFeedbackConstants
import android.view.View
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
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
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.Editor
import dev.negs.app.tr
import java.util.Locale
import kotlin.math.roundToInt

private const val LOUPE_OUT_PX = 180

private fun loupeHapticTick(view: View) {
    view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
}

private fun loupeHapticGesture(view: View, start: Boolean) {
    view.performHapticFeedback(
        if (Build.VERSION.SDK_INT >= 30) {
            if (start) HapticFeedbackConstants.GESTURE_START else HapticFeedbackConstants.GESTURE_END
        } else {
            HapticFeedbackConstants.CLOCK_TICK
        },
    )
}

/**
 * Thin Compose overlay for the rendered-grain loupe: all pixel magnification,
 * 5×5 high-pass residual isolation, and grain statistics come directly from
 * the Rust engine (`spektrafilm-native` `grain_loupe` RPC).
 */
@Composable
fun GrainLoupeOverlay(
    editor: Editor,
    onClose: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val frame = editor.frame ?: return
    val hapticView = LocalView.current
    val out = editor.outputSize() ?: return
    val border = editor.border
    val textureKey = editor.textureKey(out.first, out.second)
    val texture = editor.borderTexture?.takeIf { it.first == textureKey }?.second
    val textureSize = texture?.let { it.width to it.height }

    var normX by rememberSaveable { mutableFloatStateOf(0.5f) }
    var normY by rememberSaveable { mutableFloatStateOf(0.5f) }
    var zoom by rememberSaveable { mutableIntStateOf(4) }
    var mode by rememberSaveable { mutableStateOf("rendered") }
    var reading by remember { mutableStateOf<Editor.GrainLoupeReading?>(null) }
    var reticleAreaSize by remember { mutableStateOf(IntSize.Zero) }

    val qx = (normX * 200f).roundToInt()
    val qy = (normY * 200f).roundToInt()
    LaunchedEffect(frame.bitmap, editor.crop, editor.rotation, editor.flip, zoom, mode, qx, qy) {
        val next = editor.grainLoupe(normX, normY, zoom, mode, LOUPE_OUT_PX)
        if (next != null) reading = next
    }

    Box(modifier) {
        // Objective reticle layer aligned to PhotoView's padded photo area.
        Box(
            Modifier
                .fillMaxSize()
                .statusBarsPadding()
                .padding(start = 12.dp, end = 12.dp, top = 56.dp, bottom = 12.dp)
                .onSizeChanged { reticleAreaSize = it }
                .pointerInput(out, border, textureSize) {
                    fun updateFromOffset(pos: Offset) {
                        val rect = presentedPhotoRect(
                            size.width.toFloat(),
                            size.height.toFloat(),
                            out,
                            border,
                            textureSize,
                        )
                        if (rect.width() > 1f && rect.height() > 1f) {
                            normX = ((pos.x - rect.left) / rect.width()).coerceIn(0f, 1f)
                            normY = ((pos.y - rect.top) / rect.height()).coerceIn(0f, 1f)
                        }
                    }
                    detectTapGestures { offset ->
                        loupeHapticTick(hapticView)
                        updateFromOffset(offset)
                    }
                }
                .pointerInput(out, border, textureSize) {
                    fun updateFromOffset(pos: Offset) {
                        val rect = presentedPhotoRect(
                            size.width.toFloat(),
                            size.height.toFloat(),
                            out,
                            border,
                            textureSize,
                        )
                        if (rect.width() > 1f && rect.height() > 1f) {
                            normX = ((pos.x - rect.left) / rect.width()).coerceIn(0f, 1f)
                            normY = ((pos.y - rect.top) / rect.height()).coerceIn(0f, 1f)
                        }
                    }
                    detectDragGestures(
                        onDragStart = { start ->
                            loupeHapticGesture(hapticView, start = true)
                            updateFromOffset(start)
                        },
                        onDragEnd = { loupeHapticGesture(hapticView, start = false) },
                        onDragCancel = { loupeHapticGesture(hapticView, start = false) },
                        onDrag = { change, _ ->
                            change.consume()
                            updateFromOffset(change.position)
                        },
                    )
                },
        ) {
            if (reticleAreaSize.width > 0 && reticleAreaSize.height > 0) {
                Canvas(Modifier.fillMaxSize()) {
                    val rect = presentedPhotoRect(size.width, size.height, out, border, textureSize)
                    val cx = rect.left + normX * rect.width()
                    val cy = rect.top + normY * rect.height()
                    val center = Offset(cx, cy)
                    val screenPerPhotoPx = rect.width() / out.first.coerceAtLeast(1).toFloat()
                    val halfWindow = LOUPE_OUT_PX / zoom.toFloat() / 2f
                    val radius = (halfWindow * screenPerPhotoPx).coerceIn(10.dp.toPx(), 44.dp.toPx())

                    drawCircle(Color.Black.copy(alpha = 0.65f), radius = radius, center = center, style = Stroke(3.2.dp.toPx()))
                    drawCircle(Palette.accent, radius = radius, center = center, style = Stroke(1.5.dp.toPx()))

                    val tickOut = radius + 4.dp.toPx()
                    val tickIn = (radius - 3.dp.toPx()).coerceAtLeast(2.dp.toPx())
                    val stroke = 1.3.dp.toPx()
                    for (d in arrayOf(Offset(1f, 0f), Offset(-1f, 0f), Offset(0f, 1f), Offset(0f, -1f))) {
                        val p0 = Offset(cx + d.x * tickIn, cy + d.y * tickIn)
                        val p1 = Offset(cx + d.x * tickOut, cy + d.y * tickOut)
                        drawLine(Color.Black.copy(alpha = 0.65f), p0, p1, strokeWidth = stroke + 1.5.dp.toPx())
                        drawLine(Palette.accent, p0, p1, strokeWidth = stroke)
                    }
                    drawCircle(Color.Black.copy(alpha = 0.7f), radius = 2.4.dp.toPx(), center = center)
                    drawCircle(Palette.accent, radius = 1.3.dp.toPx(), center = center)
                }
            }
        }

        // Compact floating darkroom card.
        Surface(
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .padding(horizontal = 10.dp, vertical = 8.dp)
                .widthIn(max = 360.dp)
                .fillMaxWidth(),
            shape = RoundedCornerShape(10.dp),
            color = Palette.panel.copy(alpha = 0.95f),
            border = BorderStroke(1.dp, Palette.line),
            shadowElevation = 8.dp,
        ) {
            Row(
                Modifier.padding(8.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(
                    Modifier
                        .size(116.dp)
                        .clip(RoundedCornerShape(6.dp))
                        .background(Palette.bg)
                        .border(1.dp, Palette.line, RoundedCornerShape(6.dp)),
                ) {
                    reading?.let { res ->
                        Image(
                            bitmap = res.bitmap.asImageBitmap(),
                            contentDescription = tr("Grain Loupe"),
                            contentScale = ContentScale.Crop,
                            filterQuality = FilterQuality.None,
                            modifier = Modifier.fillMaxSize(),
                        )
                    }
                    Box(
                        Modifier
                            .align(Alignment.TopEnd)
                            .padding(4.dp)
                            .background(Color.Black.copy(alpha = 0.65f), RoundedCornerShape(4.dp))
                            .padding(horizontal = 5.dp, vertical = 1.dp),
                    ) {
                        Text(
                            text = "${zoom}×",
                            color = Palette.accent,
                            fontSize = 9.sp,
                            fontWeight = FontWeight.SemiBold,
                            fontFamily = FontFamily.Monospace,
                        )
                    }
                }

                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            text = tr("Grain Loupe"),
                            color = Palette.fg,
                            fontSize = 12.sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        Box(
                            Modifier
                                .size(24.dp)
                                .clip(RoundedCornerShape(6.dp))
                                .clickable(onClick = onClose),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(Icons.Default.Close, tr("Close"), tint = Palette.muted, modifier = Modifier.size(16.dp))
                        }
                    }

                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        for (z in listOf(2, 4, 8)) {
                            LoupePill("${z}×", zoom == z, {
                                if (zoom != z) loupeHapticTick(hapticView)
                                zoom = z
                            }, Modifier.weight(1f))
                        }
                    }

                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        LoupePill(tr("Rendered"), mode == "rendered", {
                            if (mode != "rendered") loupeHapticTick(hapticView)
                            mode = "rendered"
                        }, Modifier.weight(1f))
                        LoupePill(tr("Residual"), mode == "residual", {
                            if (mode != "residual") loupeHapticTick(hapticView)
                            mode = "residual"
                        }, Modifier.weight(1f))
                    }

                    val stats = reading?.let { r ->
                        String.format(
                            Locale.US,
                            "RMS %.2f%% · C %.2f%% · r₁ %+.2f · RG %+.2f · %.1f µm/px",
                            r.lumaRmsPct,
                            r.chromaRmsPct,
                            r.lag1Acf,
                            r.rgCorr,
                            r.pixelPitchUm,
                        )
                    } ?: "—"
                    Text(
                        text = stats,
                        color = Palette.muted,
                        fontSize = 10.sp,
                        fontFamily = FontFamily.Monospace,
                        lineHeight = 13.sp,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}

@Composable
private fun LoupePill(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val shape = RoundedCornerShape(6.dp)
    Box(
        modifier
            .height(24.dp)
            .clip(shape)
            .background(if (selected) Palette.accent else Palette.field)
            .border(1.dp, if (selected) Palette.accent else Palette.line, shape)
            .clickable(onClick = onClick)
            .padding(horizontal = 4.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            color = if (selected) Palette.bg else Palette.muted,
            fontSize = 10.sp,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
