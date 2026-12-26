package dev.negs.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import dev.negs.app.DodgeBurnKind
import dev.negs.app.DodgeBurnShape
import dev.negs.app.Editor
import dev.negs.app.PresentedBounds
import dev.negs.app.RetouchMath
import dev.negs.app.RetouchTool
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * Interactive touch overlay for Heal spots/strokes, Dodge & Burn brush/gradient/ellipse,
 * live mask preview, and Negative Scan point picking (base/neutral).
 * Uses [PresentedBounds] matching `drawPresented` pixel-for-pixel across aspect ratios,
 * borders, pinch zoom, and pan.
 */
@Composable
fun RetouchOverlay(
    editor: Editor,
    outSize: Pair<Int, Int>,
    borderW: Int,
    borderH: Int,
    borderX: Int,
    borderY: Int,
    zoom: Float,
    pan: Offset,
    modifier: Modifier = Modifier,
    maskBitmap: ImageBitmap? = null,
) {
    val activePick = editor.negativePickMode
    val tool = editor.retouchTool
    val currentStroke = remember { mutableStateListOf<Pair<Double, Double>>() }
    var dragStart by remember { mutableStateOf<Pair<Double, Double>?>(null) }
    var dragEnd by remember { mutableStateOf<Pair<Double, Double>?>(null) }

    val latestEditor by rememberUpdatedState(editor)
    val latestPick by rememberUpdatedState(activePick)
    val latestTool by rememberUpdatedState(tool)
    val latestOut by rememberUpdatedState(outSize)
    val latestBorder by rememberUpdatedState(listOf(borderW, borderH, borderX, borderY))
    val latestZoom by rememberUpdatedState(zoom)
    val latestPan by rememberUpdatedState(pan)

    fun boundsFor(viewW: Double, viewH: Double): PresentedBounds {
        val (ow, oh) = latestOut
        val b = latestBorder
        return PresentedBounds.compute(
            viewW = viewW,
            viewH = viewH,
            photoW = ow.toDouble(),
            photoH = oh.toDouble(),
            borderW = b[0].toDouble(),
            borderH = b[1].toDouble(),
            borderX = b[2].toDouble(),
            borderY = b[3].toDouble(),
            zoom = latestZoom.toDouble(),
            panX = latestPan.x.toDouble(),
            panY = latestPan.y.toDouble(),
        )
    }

    fun toPhoto(offset: Offset, size: IntSize, requireInside: Boolean): Pair<Double, Double>? {
        val bounds = boundsFor(size.width.toDouble().coerceAtLeast(1.0), size.height.toDouble().coerceAtLeast(1.0))
        if (requireInside && !bounds.contains(offset.x.toDouble(), offset.y.toDouble())) return null
        val (u, v) = bounds.toShown(offset.x.toDouble(), offset.y.toDouble(), clamp = true)
        val ed = latestEditor
        return RetouchMath.shownToPhoto(u, v, ed.crop, ed.rotation, ed.flip)
    }

    fun toCanvas(px: Double, py: Double, bounds: PresentedBounds): Offset {
        val (u, v) = RetouchMath.photoToShown(px, py, editor.crop, editor.rotation, editor.flip)
        val (sx, sy) = bounds.toScreen(u, v)
        return Offset(sx.toFloat(), sy.toFloat())
    }

    Canvas(
        modifier
            .fillMaxSize()
            .pointerInput(activePick, tool, editor.dbKind) {
                detectTapGestures { offset ->
                    val pt = toPhoto(offset, size, requireInside = true) ?: return@detectTapGestures
                    val ed = latestEditor
                    when (latestPick) {
                        Editor.NegativePickMode.Base -> ed.negativeBase(pt)
                        Editor.NegativePickMode.Neutral -> ed.negativeNeutral(pt)
                        null -> when (latestTool) {
                            RetouchTool.Heal -> ed.addHealStroke(listOf(pt))
                            RetouchTool.DodgeBurn -> if (ed.dbKind == DodgeBurnKind.Brush) {
                                ed.addDodgeBurnBrush(listOf(pt))
                            }
                        }
                    }
                }
            }
            .pointerInput(activePick, tool, editor.dbKind) {
                if (activePick != null) return@pointerInput
                detectDragGestures(
                    onDragStart = { offset ->
                        val pt = toPhoto(offset, size, requireInside = true) ?: return@detectDragGestures
                        currentStroke.clear()
                        currentStroke.add(pt)
                        dragStart = pt
                        dragEnd = pt
                    },
                    onDrag = { change, _ ->
                        if (dragStart == null) return@detectDragGestures
                        change.consume()
                        val pt = toPhoto(change.position, size, requireInside = false) ?: return@detectDragGestures
                        if (latestTool == RetouchTool.Heal || latestEditor.dbKind == DodgeBurnKind.Brush) {
                            currentStroke.add(pt)
                        } else {
                            dragEnd = pt
                        }
                    },
                    onDragEnd = {
                        if (dragStart == null) return@detectDragGestures
                        val ed = latestEditor
                        if (latestTool == RetouchTool.Heal) {
                            val thinned = RetouchMath.thinPoints(currentStroke.toList())
                            if (thinned.isNotEmpty()) ed.addHealStroke(thinned)
                        } else {
                            when (ed.dbKind) {
                                DodgeBurnKind.Brush -> {
                                    val thinned = RetouchMath.thinPoints(currentStroke.toList())
                                    if (thinned.isNotEmpty()) ed.addDodgeBurnBrush(thinned)
                                }
                                DodgeBurnKind.Gradient -> {
                                    val a = dragStart
                                    val b = dragEnd
                                    if (a != null && b != null && hypot(b.first - a.first, b.second - a.second) > 0.02) {
                                        ed.addDodgeBurnGradient(a, b)
                                    }
                                }
                                DodgeBurnKind.Ellipse -> {
                                    val a = dragStart
                                    val b = dragEnd
                                    if (a != null && b != null) {
                                        val rx = max(0.03, kotlin.math.abs(b.first - a.first))
                                        val ry = max(0.03, kotlin.math.abs(b.second - a.second))
                                        ed.addDodgeBurnEllipse(a, rx to ry)
                                    }
                                }
                            }
                        }
                        currentStroke.clear()
                        dragStart = null
                        dragEnd = null
                    },
                    onDragCancel = {
                        currentStroke.clear()
                        dragStart = null
                        dragEnd = null
                    },
                )
            },
    ) {
        val bounds = boundsFor(size.width.toDouble(), size.height.toDouble())
        val longEdge = max(bounds.width, bounds.height).toFloat()

        // Optional live mask bitmap (red = burn, blue = dodge), fitted strictly inside the photo rect.
        if (editor.showDbMask && maskBitmap != null) {
            drawImage(
                image = maskBitmap,
                dstOffset = IntOffset(bounds.left.roundToInt(), bounds.top.roundToInt()),
                dstSize = IntSize(bounds.width.roundToInt().coerceAtLeast(1), bounds.height.roundToInt().coerceAtLeast(1)),
                alpha = 0.72f,
            )
        }

        // Heal repair outlines
        if (editor.retouchTool == RetouchTool.Heal) {
            editor.repairs.forEachIndexed { idx, repair ->
                val selected = idx == editor.selectedRepairIndex
                val col = if (selected) Palette.accent else Color.White.copy(alpha = 0.65f)
                val rPx = (repair.radius * longEdge).toFloat().coerceAtLeast(4.dp.toPx())
                if (repair.points.size == 1) {
                    val p = toCanvas(repair.points[0].first, repair.points[0].second, bounds)
                    drawCircle(col, rPx, p, style = Stroke(if (selected) 2.dp.toPx() else 1.dp.toPx()))
                    if (selected) {
                        val src = toCanvas(repair.points[0].first + repair.sourceDx, repair.points[0].second + repair.sourceDy, bounds)
                        drawLine(Palette.accent.copy(alpha = 0.6f), p, src, 1.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(6f, 6f)))
                        drawCircle(Palette.accent.copy(alpha = 0.75f), rPx * 0.85f, src, style = Stroke(1.dp.toPx()))
                    }
                } else {
                    val path = Path()
                    repair.points.forEachIndexed { i, (px, py) ->
                        val o = toCanvas(px, py, bounds)
                        if (i == 0) path.moveTo(o.x, o.y) else path.lineTo(o.x, o.y)
                    }
                    drawPath(path, col, style = Stroke(rPx * 1.1f, cap = StrokeCap.Round, join = StrokeJoin.Round))
                }
            }
        }

        // Dodge & Burn shape guides
        if (editor.retouchTool == RetouchTool.DodgeBurn) {
            editor.dodgeBurn.forEachIndexed { idx, adj ->
                if (!adj.on) return@forEachIndexed
                val selected = idx == editor.selectedDbIndex
                val baseColor = if (adj.stops >= 0.0) Color(0xFFE5534B) else Color(0xFF4A90E2)
                val strokeCol = if (selected) baseColor else baseColor.copy(alpha = 0.5f)
                when (val s = adj.shape) {
                    is DodgeBurnShape.Brush -> {
                        if (selected || editor.showDbMask) {
                            s.strokes.forEach { st ->
                                val rPx = (st.radius * longEdge).toFloat().coerceAtLeast(3.dp.toPx())
                                val path = Path()
                                st.points.forEachIndexed { i, (px, py) ->
                                    val o = toCanvas(px, py, bounds)
                                    if (i == 0) path.moveTo(o.x, o.y) else path.lineTo(o.x, o.y)
                                }
                                drawPath(path, strokeCol.copy(alpha = 0.35f), style = Stroke(rPx * 1.5f, cap = StrokeCap.Round, join = StrokeJoin.Round))
                            }
                        }
                    }
                    is DodgeBurnShape.Gradient -> {
                        val a = toCanvas(s.full.first, s.full.second, bounds)
                        val b = toCanvas(s.none.first, s.none.second, bounds)
                        drawLine(strokeCol, a, b, strokeWidth = if (selected) 2.dp.toPx() else 1.2.dp.toPx())
                        drawCircle(strokeCol, 5.dp.toPx(), a)
                        drawCircle(Palette.bg, 3.dp.toPx(), b)
                        drawCircle(strokeCol, 5.dp.toPx(), b, style = Stroke(1.5.dp.toPx()))
                    }
                    is DodgeBurnShape.Ellipse -> {
                        val c = toCanvas(s.centre.first, s.centre.second, bounds)
                        val rx = (s.radii.first * longEdge).toFloat()
                        val ry = (s.radii.second * longEdge).toFloat()
                        withTransform({ rotate(s.angleDeg.toFloat(), c) }) {
                            drawOval(
                                color = strokeCol,
                                topLeft = Offset(c.x - rx, c.y - ry),
                                size = Size(rx * 2f, ry * 2f),
                                style = Stroke(
                                    width = if (selected) 2.dp.toPx() else 1.2.dp.toPx(),
                                    pathEffect = if (s.outside) PathEffect.dashPathEffect(floatArrayOf(10f, 8f)) else null,
                                ),
                            )
                        }
                        drawCircle(strokeCol, 4.dp.toPx(), c)
                    }
                }
            }
        }

        // In-progress stroke / shape preview
        if (currentStroke.isNotEmpty() && (editor.retouchTool == RetouchTool.Heal || editor.dbKind == DodgeBurnKind.Brush)) {
            val rPx = ((if (editor.retouchTool == RetouchTool.Heal) editor.healRadius else editor.dbRadius) * longEdge).toFloat()
            val path = Path()
            currentStroke.forEachIndexed { i, (px, py) ->
                val o = toCanvas(px, py, bounds)
                if (i == 0) path.moveTo(o.x, o.y) else path.lineTo(o.x, o.y)
            }
            if (currentStroke.size == 1) {
                val o = toCanvas(currentStroke[0].first, currentStroke[0].second, bounds)
                drawCircle(Palette.accent.copy(alpha = 0.55f), rPx.coerceAtLeast(4.dp.toPx()), o, style = Stroke(1.5.dp.toPx()))
            } else {
                drawPath(path, Palette.accent.copy(alpha = 0.45f), style = Stroke(rPx * 1.4f, cap = StrokeCap.Round, join = StrokeJoin.Round))
            }
        } else if (dragStart != null && dragEnd != null && editor.retouchTool == RetouchTool.DodgeBurn) {
            val a = toCanvas(dragStart!!.first, dragStart!!.second, bounds)
            val b = toCanvas(dragEnd!!.first, dragEnd!!.second, bounds)
            when (editor.dbKind) {
                DodgeBurnKind.Gradient -> {
                    drawLine(Palette.accent, a, b, 2.dp.toPx())
                    drawCircle(Palette.accent, 5.dp.toPx(), a)
                    drawCircle(Palette.accent, 5.dp.toPx(), b, style = Stroke(1.5.dp.toPx()))
                }
                DodgeBurnKind.Ellipse -> {
                    val rx = max(12f, kotlin.math.abs(b.x - a.x))
                    val ry = max(12f, kotlin.math.abs(b.y - a.y))
                    drawOval(Palette.accent, Offset(a.x - rx, a.y - ry), Size(rx * 2f, ry * 2f), style = Stroke(1.5.dp.toPx()))
                }
                else -> {}
            }
        }

        // Crosshair border around the actual fitted photo while picking negative base or neutral point
        if (activePick != null) {
            val tint = if (activePick == Editor.NegativePickMode.Base) Palette.accent else Color(0xFF7BB7D8)
            drawRect(
                tint.copy(alpha = 0.72f),
                Offset(bounds.left.toFloat(), bounds.top.toFloat()),
                Size(bounds.width.toFloat(), bounds.height.toFloat()),
                style = Stroke(1.5.dp.toPx()),
            )
        }
    }
}
