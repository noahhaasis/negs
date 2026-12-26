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
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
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
                Text(tr("Export"), style = NegsType.sectionTitle.copy(fontSize = 20.sp, lineHeight = 24.sp), color = Palette.fg)
                Spacer(Modifier.weight(1f))
                outputDims?.let { (w, h) ->
                    Text(
                        "$w × $h px",
                        style = NegsType.numeric,
                        color = Palette.muted,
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

            // Quality (JPEG) or Bit depth (PNG / TIFF)
            if (opts.format == ExportFormat.Jpeg) {
                Column {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        SectionLabel(tr("Quality"))
                        Spacer(Modifier.weight(1f))
                        Text(
                            "${opts.jpegQuality}",
                            style = NegsType.numeric,
                            color = Palette.fg,
                        )
                    }
                    NegsSlider(
                        value = opts.jpegQuality.toFloat().coerceIn(60f, 100f),
                        onValueChange = { v ->
                            val q = v.roundToInt().coerceIn(60, 100)
                            editor.updateExportOptions { it.copy(jpegQuality = q) }
                        },
                        valueRange = 60f..100f,
                    )
                }
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    SectionLabel(tr("Bit depth"))
                    val currentDepth = opts.effectiveBitDepth()
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        listOf(8 to tr("8-bit"), 16 to tr("16-bit")).forEach { (depth, label) ->
                            val locked16 = opts.colorSpace.requires16Bit && depth == 8
                            SegmentChip(
                                label = label,
                                selected = currentDepth == depth,
                                modifier = Modifier.weight(1f),
                            ) {
                                if (!locked16) editor.updateExportOptions { it.copy(bitDepth = depth) }
                            }
                        }
                    }
                    if (opts.colorSpace.requires16Bit) {
                        Text(tr("ProPhoto RGB requires 16-bit output."), color = Palette.faint, fontSize = 11.sp)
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
                        val allowed = !(opts.format == ExportFormat.Jpeg && cs.requires16Bit)
                        SegmentChip(
                            label = cs.label,
                            selected = opts.effectiveColorSpace() == cs,
                            modifier = Modifier.weight(1f),
                        ) {
                            if (allowed) {
                                editor.updateExportOptions {
                                    it.copy(
                                        colorSpace = cs,
                                        bitDepth = if (cs.requires16Bit) 16 else it.bitDepth,
                                    )
                                }
                            }
                        }
                    }
                }
            }

            // EXIF metadata
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(tr("Keep EXIF metadata"), color = Palette.fg, fontSize = 14.sp, modifier = Modifier.weight(1f))
                NegsSwitch(
                    checked = opts.copyMetadata,
                    onCheckedChange = { keep -> editor.updateExportOptions { it.copy(copyMetadata = keep) } },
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
            .background(if (selected) Palette.accent.copy(alpha = 0.16f) else Palette.field)
            .border(0.8.dp, if (selected) Palette.accent.copy(alpha = 0.62f) else Palette.hairline, shape)
            .clickable(onClick = onClick)
            .padding(horizontal = 8.dp, vertical = 9.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            label,
            color = if (selected) Palette.fg else Palette.muted,
            fontSize = 12.sp,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
            maxLines = 1,
        )
    }
}

@Composable
private fun ChoiceChip(label: String, selected: Boolean, onClick: () -> Unit) {
    OutlinedChoiceChip(label = label, selected = selected, onClick = onClick)
}
