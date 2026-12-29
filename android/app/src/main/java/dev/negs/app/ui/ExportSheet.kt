package dev.negs.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.BorderLayout
import dev.negs.app.Editor
import dev.negs.app.ExportColorSpace
import dev.negs.app.ExportFormat
import dev.negs.app.tr
import kotlin.math.roundToInt

private const val MIN_CUSTOM_PX = 320
private const val MAX_CUSTOM_PX = 12000

/** Bottom sheet for configuring format, quality/bit depth, resize, color space and EXIF before export. */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun ExportSheet(editor: Editor, onDismiss: () -> Unit) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val opts = editor.exportOptions

    var customSelected by remember {
        mutableStateOf(opts.longEdgePx != null && opts.longEdgePx != 2048 && opts.longEdgePx != 4096)
    }
    var customText by remember {
        mutableStateOf((opts.longEdgePx ?: 2048).toString())
    }

    val outputDims = editor.outputSize()?.let { (w, h) ->
        val (bw, bh) = if (editor.border.exported(w, h)) {
            val texSize = editor.borderTexture?.second?.let { it.width to it.height }
            val layout = BorderLayout.of(editor.border, w, h, texSize)
            layout.width to layout.height
        } else {
            w to h
        }
        opts.outputDimensions(bw, bh)
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = Palette.panel,
        contentColor = Palette.fg,
    ) {
        Column(
            Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 18.dp)
                .navigationBarsPadding()
                .padding(bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom) {
                Text(tr("Export"), fontSize = 18.sp, fontWeight = FontWeight.SemiBold, color = Palette.fg)
                Spacer(Modifier.weight(1f))
                outputDims?.let { (w, h) ->
                    Text(
                        "$w × $h px",
                        color = Palette.muted,
                        fontSize = 13.sp,
                        style = LocalTextStyle.current.copy(fontFeatureSettings = "tnum"),
                    )
                }
            }

            // Format
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                SectionLabel(tr("Format"))
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    ExportFormat.entries.forEach { fmt ->
                        SegmentChip(
                            label = fmt.label,
                            selected = opts.format == fmt,
                            modifier = Modifier.weight(1f),
                        ) {
                            editor.updateExportOptions { it.copy(format = fmt) }
                        }
                    }
                }
            }

            // Quality (JPEG / lossy HEIC), compression mode (HEIC), and Bit depth (HEIC / PNG / TIFF)
            if (opts.format == ExportFormat.Heic) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    SectionLabel(tr("Compression"))
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        listOf(false to tr("Lossy"), true to tr("Lossless")).forEach { (lossless, label) ->
                            SegmentChip(
                                label = label,
                                selected = opts.heicLossless == lossless,
                                modifier = Modifier.weight(1f),
                            ) {
                                editor.updateExportOptions { it.copy(heicLossless = lossless) }
                            }
                        }
                    }
                }
            }

            if (opts.format == ExportFormat.Jpeg || (opts.format == ExportFormat.Heic && !opts.heicLossless)) {
                Column {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        SectionLabel(tr("Quality"))
                        Spacer(Modifier.weight(1f))
                        Text(
                            "${opts.jpegQuality}",
                            color = Palette.fg,
                            fontSize = 13.sp,
                            style = LocalTextStyle.current.copy(fontFeatureSettings = "tnum"),
                        )
                    }
                    Slider(
                        value = opts.jpegQuality.toFloat().coerceIn(60f, 100f),
                        onValueChange = { v ->
                            val q = v.roundToInt().coerceIn(60, 100)
                            editor.updateExportOptions { it.copy(jpegQuality = q) }
                        },
                        valueRange = 60f..100f,
                        colors = SliderDefaults.colors(
                            thumbColor = Palette.fg,
                            activeTrackColor = Palette.accent,
                            inactiveTrackColor = Palette.field,
                        ),
                        modifier = Modifier.height(34.dp),
                    )
                }
            }

            if (opts.format != ExportFormat.Jpeg) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    SectionLabel(tr("Bit depth"))
                    val currentDepth = opts.effectiveBitDepth()
                    val choices = if (opts.format == ExportFormat.Heic) {
                        listOf(8 to tr("8-bit"), 10 to tr("10-bit"))
                    } else {
                        listOf(8 to tr("8-bit"), 16 to tr("16-bit"))
                    }
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        choices.forEach { (depth, label) ->
                            SegmentChip(
                                label = label,
                                selected = currentDepth == depth,
                                modifier = Modifier.weight(1f),
                            ) {
                                editor.updateExportOptions { it.copy(bitDepth = depth) }
                            }
                        }
                    }
                }
            }

            // Size
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                SectionLabel(tr("Size"))
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    ChoiceChip(tr("Original"), !customSelected && opts.longEdgePx == null) {
                        customSelected = false
                        editor.updateExportOptions { it.copy(longEdgePx = null) }
                    }
                    ChoiceChip("2048 px", !customSelected && opts.longEdgePx == 2048) {
                        customSelected = false
                        editor.updateExportOptions { it.copy(longEdgePx = 2048) }
                    }
                    ChoiceChip("4096 px", !customSelected && opts.longEdgePx == 4096) {
                        customSelected = false
                        editor.updateExportOptions { it.copy(longEdgePx = 4096) }
                    }
                    ChoiceChip(tr("Custom"), customSelected) {
                        customSelected = true
                        val px = customText.toIntOrNull()?.coerceIn(MIN_CUSTOM_PX, MAX_CUSTOM_PX) ?: 2048
                        customText = px.toString()
                        editor.updateExportOptions { it.copy(longEdgePx = px) }
                    }
                }
                if (customSelected) {
                    val parsed = customText.toIntOrNull()
                    val invalid = parsed == null || parsed !in MIN_CUSTOM_PX..MAX_CUSTOM_PX
                    OutlinedTextField(
                        value = customText,
                        onValueChange = { raw ->
                            val digits = raw.filter { it.isDigit() }.take(5)
                            customText = digits
                            digits.toIntOrNull()?.takeIf { it in MIN_CUSTOM_PX..MAX_CUSTOM_PX }?.let { px ->
                                editor.updateExportOptions { it.copy(longEdgePx = px) }
                            }
                        },
                        label = { Text(tr("Long edge (px)"), fontSize = 12.sp) },
                        supportingText = if (invalid) {
                            { Text("$MIN_CUSTOM_PX–$MAX_CUSTOM_PX px", color = Palette.danger, fontSize = 11.sp) }
                        } else null,
                        isError = invalid,
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        textStyle = TextStyle(fontSize = 14.sp, color = Palette.fg),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }

            // Color space
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                SectionLabel(tr("Color space"))
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    ExportColorSpace.entries.forEach { cs ->
                        SegmentChip(
                            label = cs.label,
                            selected = opts.colorSpace == cs,
                            modifier = Modifier.weight(1f),
                        ) {
                            editor.updateExportOptions { it.copy(colorSpace = cs) }
                        }
                    }
                }
            }

            // EXIF metadata
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(tr("Keep EXIF metadata"), color = Palette.fg, fontSize = 14.sp, modifier = Modifier.weight(1f))
                Switch(
                    checked = opts.copyMetadata,
                    onCheckedChange = { keep -> editor.updateExportOptions { it.copy(copyMetadata = keep) } },
                    colors = SwitchDefaults.colors(
                        checkedThumbColor = Palette.bg,
                        checkedTrackColor = Palette.accent,
                        uncheckedThumbColor = Palette.muted,
                        uncheckedTrackColor = Palette.field,
                        uncheckedBorderColor = Palette.line,
                    ),
                )
            }

            // Primary Export button
            Button(
                onClick = {
                    onDismiss()
                    editor.export()
                },
                enabled = !editor.exporting && editor.frame != null,
                colors = ButtonDefaults.buttonColors(containerColor = Palette.accent, contentColor = Palette.bg),
                modifier = Modifier.fillMaxWidth().height(46.dp),
                shape = RoundedCornerShape(10.dp),
            ) {
                Text(tr("Export"), fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
            }
        }
    }
}

@Composable
private fun SectionLabel(text: String) {
    Text(text, color = Palette.muted, fontSize = 13.sp, fontWeight = FontWeight.Medium)
}

@Composable
private fun SegmentChip(label: String, selected: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    val shape = RoundedCornerShape(10.dp)
    Box(
        modifier
            .clip(shape)
            .border(1.dp, if (selected) Palette.accent else Palette.line, shape)
            .background(if (selected) Palette.accent.copy(alpha = 0.18f) else Palette.field)
            .clickable(onClick = onClick)
            .padding(horizontal = 8.dp, vertical = 9.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            label,
            color = if (selected) Palette.fg else Palette.muted,
            fontSize = 13.sp,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
            maxLines = 1,
        )
    }
}

@Composable
private fun ChoiceChip(label: String, selected: Boolean, onClick: () -> Unit) {
    val shape = RoundedCornerShape(14.dp)
    Box(
        Modifier
            .clip(shape)
            .border(1.dp, if (selected) Palette.accent else Palette.line, shape)
            .background(if (selected) Palette.accent.copy(alpha = 0.18f) else Palette.field)
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 7.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            label,
            color = if (selected) Palette.fg else Palette.muted,
            fontSize = 13.sp,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
        )
    }
}
