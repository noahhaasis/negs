package dev.negs.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.unit.dp
import dev.negs.app.RgbHistogram

private val HistRed = Color(0xFFE85D55)
private val HistGreen = Color(0xFF62C370)
private val HistBlue = Color(0xFF5C9CE6)

/** Floating live RGB + luminance histogram overlay over the photo stage. */
@Composable
fun HistogramOverlay(histogram: RgbHistogram, modifier: Modifier = Modifier) {
    val shape = RoundedCornerShape(8.dp)
    Box(
        modifier
            .size(width = 116.dp, height = 46.dp)
            .clip(shape)
            .background(Palette.bg.copy(alpha = 0.72f))
            .border(1.dp, Palette.line, shape)
            .padding(horizontal = 4.dp, vertical = 4.dp),
    ) {
        Canvas(Modifier.fillMaxSize()) {
            val strokePx = 1.dp.toPx()
            drawChannel(histogram.red, HistRed, fillAlpha = 0.35f, strokeAlpha = 0.85f, strokeWidth = strokePx)
            drawChannel(histogram.green, HistGreen, fillAlpha = 0.35f, strokeAlpha = 0.85f, strokeWidth = strokePx)
            drawChannel(histogram.blue, HistBlue, fillAlpha = 0.35f, strokeAlpha = 0.85f, strokeWidth = strokePx)
            drawChannel(histogram.luma, Palette.fg, fillAlpha = 0f, strokeAlpha = 0.45f, strokeWidth = 0.8.dp.toPx())
        }
    }
}

private fun DrawScope.drawChannel(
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

    val strokePath = Path().apply {
        moveTo(0f, yOf(0))
        var prevX = 0f
        var prevY = yOf(0)
        for (i in 1 until n) {
            val x = i * stepX
            val y = yOf(i)
            val midX = (prevX + x) * 0.5f
            val midY = (prevY + y) * 0.5f
            quadraticTo(prevX, prevY, midX, midY)
            prevX = x
            prevY = y
        }
        lineTo(w, yOf(n - 1))
    }

    if (fillAlpha > 0f) {
        val fillPath = Path().apply {
            addPath(strokePath)
            lineTo(w, h)
            lineTo(0f, h)
            close()
        }
        drawPath(fillPath, color = color.copy(alpha = fillAlpha))
    }
    if (strokeAlpha > 0f) {
        drawPath(
            strokePath,
            color = color.copy(alpha = strokeAlpha),
            style = Stroke(width = strokeWidth, cap = StrokeCap.Round, join = StrokeJoin.Round),
        )
    }
}
