package dev.negs.app.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.Editor
import dev.negs.app.SoftProof
import dev.negs.app.tr
import java.util.Locale

/**
 * Universal soft-proof & PC↔Phone display calibration dialog.
 * Strictly preview-only: exports never apply viewing offsets or paper sims.
 */
@Composable
fun SoftProofDialog(
    editor: Editor,
    onDismiss: () -> Unit,
) {
    val opts = editor.proofOptions
    val stats = editor.proofStats
    val cardBitmap = remember(opts) {
        val raw = SoftProof.calibrationCardBitmap(320, 180)
        if (opts.enabled) SoftProof.proofBitmap(raw, opts).first else raw
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = Palette.panel,
        title = {
            Text(tr("Soft-proof & calibrate"), color = Palette.fg, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
        },
        text = {
            Column(
                Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(tr("Enable soft-proofing"), color = Palette.fg, fontSize = 13.sp, fontWeight = FontWeight.Medium)
                    Switch(
                        checked = opts.enabled,
                        onCheckedChange = { editor.updateProofOptions(opts.copy(enabled = it)) },
                    )
                }
                Text(
                    tr("Preview only — never baked into exports."),
                    color = Palette.faint, fontSize = 11.sp,
                )

                Text(tr("Target viewing profile"), color = Palette.muted, fontSize = 12.sp)
                Row(
                    Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    SoftProof.ProofProfile.entries.forEach { profile ->
                        val label = when (profile) {
                            SoftProof.ProofProfile.Srgb -> tr("sRGB (Web / Standard Phone)")
                            SoftProof.ProofProfile.DisplayP3 -> tr("Display P3 (OLED Phone / Mac)")
                            SoftProof.ProofProfile.AdobeRgb -> tr("Adobe RGB (Print Lab)")
                            SoftProof.ProofProfile.Rec2020 -> tr("Rec. 2020 (Wide Gamut)")
                            SoftProof.ProofProfile.MattePaper -> tr("Matte Paper (D50)")
                            SoftProof.ProofProfile.GlossyPaper -> tr("Glossy Paper (D50)")
                        }
                        FilterChip(
                            selected = opts.targetProfile == profile,
                            onClick = { editor.updateProofOptions(opts.copy(targetProfile = profile, enabled = true)) },
                            label = { Text(label, fontSize = 11.sp, maxLines = 1) },
                        )
                    }
                }

                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    SoftProof.ProofIntent.entries.forEach { intent ->
                        val label = when (intent) {
                            SoftProof.ProofIntent.Perceptual -> tr("Perceptual")
                            SoftProof.ProofIntent.RelativeColorimetric -> tr("Relative")
                        }
                        FilterChip(
                            selected = opts.intent == intent,
                            onClick = { editor.updateProofOptions(opts.copy(intent = intent)) },
                            label = { Text(label, fontSize = 11.sp) },
                        )
                    }
                }

                Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(tr("Highlight out-of-gamut pixels"), color = Palette.fg, fontSize = 12.sp)
                    Switch(
                        checked = opts.showGamutWarning,
                        onCheckedChange = { editor.updateProofOptions(opts.copy(showGamutWarning = it)) },
                    )
                }

                if (opts.targetProfile.isPaper) {
                    Row(
                        Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(tr("Simulate paper white"), color = Palette.fg, fontSize = 12.sp)
                        Switch(
                            checked = opts.simulatePaperWhite,
                            onCheckedChange = { editor.updateProofOptions(opts.copy(simulatePaperWhite = it)) },
                        )
                    }
                    Row(
                        Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(tr("Simulate black ink"), color = Palette.fg, fontSize = 12.sp)
                        Switch(
                            checked = opts.simulateBlackInk,
                            onCheckedChange = { editor.updateProofOptions(opts.copy(simulateBlackInk = it)) },
                        )
                    }
                }

                HorizontalDivider(color = Palette.line)
                Text(tr("Ambient viewing level"), color = Palette.muted, fontSize = 12.sp)
                Row(
                    Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    SoftProof.AmbientPreset.entries.forEach { preset ->
                        val label = when (preset) {
                            SoftProof.AmbientPreset.DimStudio -> tr("Dim 80 cd/m²")
                            SoftProof.AmbientPreset.Office -> tr("Office 120 cd/m²")
                            SoftProof.AmbientPreset.DaylightPhone -> tr("Phone 350 cd/m²")
                            SoftProof.AmbientPreset.OutdoorSun -> tr("Sun 800 cd/m²")
                        }
                        FilterChip(
                            selected = opts.ambient == preset,
                            onClick = { editor.updateProofOptions(opts.copy(ambient = preset)) },
                            label = { Text(label, fontSize = 11.sp, maxLines = 1) },
                        )
                    }
                }

                HorizontalDivider(color = Palette.line)
                Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(tr("PC ↔ phone display match"), color = Palette.fg, fontSize = 13.sp, fontWeight = FontWeight.Medium)
                    TextButton(onClick = {
                        editor.updateProofOptions(opts.copy(deviceOffset = SoftProof.DeviceViewingOffset()))
                    }) {
                        Text(tr("Reset"), color = Palette.muted, fontSize = 11.sp)
                    }
                }

                Text(
                    tr("Display warmth shift: {k} K", "k" to String.format(Locale.ROOT, "%+.0f", opts.deviceOffset.whiteKelvinShift)),
                    color = Palette.muted, fontSize = 11.sp, fontFamily = FontFamily.Monospace,
                )
                Slider(
                    value = opts.deviceOffset.whiteKelvinShift.toFloat(),
                    onValueChange = {
                        editor.updateProofOptions(opts.copy(deviceOffset = opts.deviceOffset.copy(whiteKelvinShift = it.toDouble())))
                    },
                    valueRange = -1500f..1500f,
                )

                Text(
                    tr("Midtone gamma offset: {g}", "g" to String.format(Locale.ROOT, "%+.2f", opts.deviceOffset.gammaOffset)),
                    color = Palette.muted, fontSize = 11.sp, fontFamily = FontFamily.Monospace,
                )
                Slider(
                    value = opts.deviceOffset.gammaOffset.toFloat(),
                    onValueChange = {
                        editor.updateProofOptions(opts.copy(deviceOffset = opts.deviceOffset.copy(gammaOffset = it.toDouble())))
                    },
                    valueRange = -0.25f..0.25f,
                )

                Text(
                    tr("Black lift: {b}", "b" to String.format(Locale.ROOT, "%.3f", opts.deviceOffset.blackLift)),
                    color = Palette.muted, fontSize = 11.sp, fontFamily = FontFamily.Monospace,
                )
                Slider(
                    value = opts.deviceOffset.blackLift.toFloat(),
                    onValueChange = {
                        editor.updateProofOptions(opts.copy(deviceOffset = opts.deviceOffset.copy(blackLift = it.toDouble())))
                    },
                    valueRange = 0f..0.06f,
                )

                Image(
                    bitmap = cardBitmap.asImageBitmap(),
                    contentDescription = tr("Display calibration reference chart"),
                    contentScale = ContentScale.FillWidth,
                    modifier = Modifier
                        .fillMaxWidth()
                        .aspectRatio(16f / 9f)
                        .clip(RoundedCornerShape(4.dp))
                        .background(Palette.bg),
                )

                if (stats != null && opts.enabled) {
                    Spacer(Modifier.height(2.dp))
                    Text(
                        tr(
                            "Gamut clip {oog}% · MAE {mae} · Luma {d} · Chroma {c}",
                            "oog" to String.format(Locale.ROOT, "%.1f", stats.outOfGamutPct),
                            "mae" to String.format(Locale.ROOT, "%.2f", stats.mae),
                            "d" to String.format(Locale.ROOT, "%+.2f", stats.meanDelta),
                            "c" to String.format(Locale.ROOT, "%.2f", stats.chromaDelta),
                        ),
                        color = if (stats.outOfGamutPct > 1.0) Palette.accent else Palette.muted,
                        fontSize = 11.sp,
                        fontFamily = FontFamily.Monospace,
                        modifier = Modifier.padding(top = 2.dp),
                    )
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text(tr("Done"), color = Palette.accent) }
        },
    )
}
