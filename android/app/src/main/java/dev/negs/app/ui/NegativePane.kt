package dev.negs.app.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.Editor
import dev.negs.app.tr

/** Collapsible Negative Scan controls wired to `negative_check`/`base`/`auto`/`meter`/`cast`/`neutral`. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun NegativeScanSection(
    editor: Editor,
    showHelp: (String, String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val picking = editor.negativePickMode
    val hasResult = editor.negativeDetected != null || editor.negativeCastStatus != null || editor.detectedNegativeFrame != null
    var expanded by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(picking, hasResult) {
        if (picking != null || hasResult) expanded = true
    }

    Column(modifier.fillMaxWidth()) {
        Row(
            Modifier
                .fillMaxWidth()
                .clickable { expanded = !expanded }
                .padding(horizontal = Space.lg, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                if (expanded) Icons.Default.ExpandLess else Icons.Default.ExpandMore,
                contentDescription = null,
                tint = Palette.faint,
                modifier = Modifier.size(18.dp),
            )
            Text(
                tr("Negative scan"),
                style = NegsType.sectionTitle,
                color = Palette.fg,
                modifier = Modifier.padding(start = 6.dp),
            )
            Box(
                Modifier
                    .clip(CircleShape)
                    .clickable {
                        showHelp(
                            tr("Negative scan"),
                            tr("Invert camera-scanned colour negatives using the engine’s film-base and minilab auto-print tools."),
                        )
                    }
                    .padding(6.dp),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    Icons.Outlined.Info,
                    contentDescription = tr("About {label}", "label" to tr("Negative scan")),
                    tint = Palette.faint,
                    modifier = Modifier.size(15.dp),
                )
            }
            Spacer(Modifier.weight(1f))
            if (picking != null) {
                Text(tr("Picking"), color = Palette.accent, fontSize = 11.sp, fontWeight = FontWeight.Medium)
            } else if (editor.negativeDetected == true) {
                Text(tr("Detected"), color = Palette.accent, fontSize = 11.sp, fontWeight = FontWeight.Medium)
            }
        }
        AnimatedVisibility(visible = expanded) {
            Column(
                Modifier.fillMaxWidth().padding(start = Space.lg, end = Space.lg, bottom = 14.dp, top = 2.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedChoiceChip(tr("Detect"), false, enabled = editor.photo != null) {
                        editor.detectNegative()
                    }
                    OutlinedChoiceChip(tr("Auto base"), false, enabled = editor.photo != null) {
                        editor.negativeBase(null)
                    }
                    OutlinedChoiceChip(
                        tr(if (picking == Editor.NegativePickMode.Base) "Tap border…" else "Pick base"),
                        selected = picking == Editor.NegativePickMode.Base,
                        enabled = editor.photo != null,
                    ) {
                        editor.negativePickMode = if (picking == Editor.NegativePickMode.Base) null else Editor.NegativePickMode.Base
                    }
                    OutlinedChoiceChip(tr("Auto print"), false, enabled = editor.photo != null) {
                        editor.negativeAuto()
                    }
                    OutlinedChoiceChip(tr("Meter"), false, enabled = editor.photo != null) {
                        editor.negativeMeter()
                    }
                    OutlinedChoiceChip(tr("Cast"), false, enabled = editor.photo != null) {
                        editor.negativeCast()
                    }
                    OutlinedChoiceChip(
                        tr(if (picking == Editor.NegativePickMode.Neutral) "Tap grey…" else "Pick grey"),
                        selected = picking == Editor.NegativePickMode.Neutral,
                        enabled = editor.photo != null,
                    ) {
                        editor.negativePickMode = if (picking == Editor.NegativePickMode.Neutral) null else Editor.NegativePickMode.Neutral
                    }
                }
                if (editor.negativeDetected == true) {
                    Text(tr("Colour negative detected."), color = Palette.accent, fontSize = 11.sp)
                } else if (editor.negativeDetected == false) {
                    Text(tr("Not a colour negative."), color = Palette.faint, fontSize = 11.sp)
                }
                editor.negativeCastStatus?.let { status ->
                    Text(status, color = Palette.muted, fontSize = 11.sp)
                }
                if (editor.detectedNegativeFrame != null) {
                    OutlinedChoiceChip(tr("Apply frame"), selected = false) {
                        editor.applyDetectedNegativeFrame()
                    }
                }
                if (picking != null) {
                    OutlinedButton(onClick = { editor.negativePickMode = null }) {
                        Text(tr("Cancel pick"), color = Palette.muted, fontSize = 12.sp)
                    }
                }
            }
        }
    }
}
