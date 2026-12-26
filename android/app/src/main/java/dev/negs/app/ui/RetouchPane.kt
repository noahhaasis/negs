package dev.negs.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.Controls
import dev.negs.app.DodgeBurnKind
import dev.negs.app.DodgeBurnLight
import dev.negs.app.Editor
import dev.negs.app.RetouchTool
import dev.negs.app.bool
import dev.negs.app.tr

/** Retouch inspector pane: Heal (dust/spot removal) and Dodge & Burn (docs/heal.md, docs/dodge-burn.md). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun RetouchPane(editor: Editor, modifier: Modifier = Modifier) {
    val lensNow = editor.get("io.lens_correction.enabled").bool() == true
    val lensMismatch = editor.repairs.any { it.lens != lensNow }

    LazyColumn(
        modifier.fillMaxWidth(),
        contentPadding = PaddingValues(horizontal = Space.lg, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        item(key = "tool-switch") {
            SegmentedToggle(
                firstLabel = tr("Heal"),
                secondLabel = tr("Dodge & Burn"),
                firstSelected = editor.retouchTool == RetouchTool.Heal,
                onSelectFirst = { editor.retouchTool = RetouchTool.Heal },
                onSelectSecond = { editor.retouchTool = RetouchTool.DodgeBurn },
            )
        }

        if (lensMismatch) {
            item(key = "lens-mismatch") {
                Text(
                    tr("Lens corrections changed since a repair was placed. Existing spots stay at their old position."),
                    color = Palette.accent,
                    fontSize = 11.sp,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(6.dp))
                        .background(Palette.accent.copy(alpha = 0.1f))
                        .border(1.dp, Palette.accent.copy(alpha = 0.35f), RoundedCornerShape(6.dp))
                        .padding(horizontal = 10.dp, vertical = 7.dp),
                )
            }
        }

        if (editor.retouchTool == RetouchTool.Heal) {
            item(key = "heal-controls") {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (editor.repairs.isEmpty()) {
                        Text(
                            tr("Tap dust · drag hairs"),
                            color = Palette.faint, fontSize = 11.sp,
                        )
                    }
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(tr("Brush size"), color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f))
                        val dotSize = (6f + (editor.healRadius / 0.06f).toFloat().coerceIn(0f, 1f) * 14f).dp
                        androidx.compose.foundation.layout.Box(
                            Modifier
                                .padding(end = 8.dp)
                                .size(dotSize)
                                .clip(androidx.compose.foundation.shape.CircleShape)
                                .border(1.2.dp, Palette.accent.copy(alpha = 0.85f), androidx.compose.foundation.shape.CircleShape),
                        )
                        Text(Controls.format(editor.healRadius * 100.0, 0.1) + "%", style = NegsType.numeric, color = Palette.muted)
                    }
                    NegsSlider(
                        value = editor.healRadius.toFloat(),
                        valueRange = 0.002f..0.06f,
                        onValueChange = { editor.healRadius = it.toDouble() },
                    )
                }
            }
            if (editor.repairs.isNotEmpty()) {
                item(key = "heal-header") {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            tr("Repairs ({n})", "n" to editor.repairs.size),
                            color = Palette.fg, fontSize = 13.sp, fontWeight = FontWeight.Medium,
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            tr("Clear all"),
                            color = Palette.faint, fontSize = 12.sp,
                            modifier = Modifier.clickable { editor.clearRepairs() }.padding(horizontal = 6.dp, vertical = 4.dp),
                        )
                    }
                }
                itemsIndexed(editor.repairs, key = { idx, _ -> "rep-$idx" }) { idx, repair ->
                    val selected = idx == editor.selectedRepairIndex
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(6.dp))
                            .background(if (selected) Palette.accent.copy(alpha = 0.14f) else Palette.field.copy(alpha = 0.5f))
                            .border(1.dp, if (selected) Palette.accent else Palette.line, RoundedCornerShape(6.dp))
                            .clickable { editor.selectedRepairIndex = idx }
                            .padding(start = 10.dp, end = 2.dp, top = 4.dp, bottom = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            tr(if (repair.points.size <= 1) "Spot {n}" else "Stroke {n}", "n" to (idx + 1)),
                            color = if (selected) Palette.fg else Palette.muted,
                            fontSize = 12.sp,
                            modifier = Modifier.weight(1f),
                        )
                        if (repair.candidates.size > 1) {
                            IconButton(onClick = { editor.cycleHealSource(idx) }, modifier = Modifier.size(30.dp)) {
                                Icon(Icons.Default.Refresh, tr("Another source"), tint = Palette.muted, modifier = Modifier.size(16.dp))
                            }
                        }
                        IconButton(onClick = { editor.removeRepair(idx) }, modifier = Modifier.size(30.dp)) {
                            Icon(Icons.Default.Close, tr("Remove"), tint = Palette.faint, modifier = Modifier.size(16.dp))
                        }
                    }
                }
            }
        } else {
            item(key = "db-controls") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        DodgeBurnLight.entries.forEach { light ->
                            OutlinedChoiceChip(tr(light.label), editor.dbLight == light) {
                                editor.dbLight = light
                                editor.dbStops = light.defaultStops
                            }
                        }
                        Spacer(Modifier.width(4.dp))
                        DodgeBurnKind.entries.forEach { kind ->
                            OutlinedChoiceChip(tr(kind.label), editor.dbKind == kind) {
                                editor.dbKind = kind
                            }
                        }
                    }
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(tr("Exposure (EV)"), color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f))
                        Text(Controls.format(editor.dbStops, 0.05), color = Palette.muted, fontSize = 12.sp)
                    }
                    NegsSlider(
                        value = editor.dbStops.toFloat(),
                        valueRange = -2f..2f,
                        onValueChange = { editor.setDbStops(it.toDouble(), interactive = true) },
                        onValueChangeFinished = { editor.settle() },
                        neutralValue = 0f,
                    )
                    if (editor.dbKind == DodgeBurnKind.Brush) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Text(tr("Brush size"), color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f))
                            Text(Controls.format(editor.dbRadius * 100.0, 0.1) + "%", color = Palette.muted, fontSize = 12.sp)
                        }
                        NegsSlider(
                            value = editor.dbRadius.toFloat(),
                            valueRange = 0.01f..0.2f,
                            onValueChange = { editor.dbRadius = it.toDouble() },
                        )
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Text(tr("Softness"), color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f))
                            Text(Controls.format(editor.dbSoftness * 100.0, 1.0) + "%", color = Palette.muted, fontSize = 12.sp)
                        }
                        NegsSlider(
                            value = editor.dbSoftness.toFloat(),
                            valueRange = 0f..1f,
                            onValueChange = { editor.dbSoftness = it.toDouble() },
                        )
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Text(tr("Keep to edges"), color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f))
                            NegsSwitch(checked = editor.dbKeepEdges, onCheckedChange = { editor.dbKeepEdges = it })
                        }
                        if (editor.selectedDbBrushAvailable()) {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                Text(tr("Erase mask"), color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f))
                                NegsSwitch(checked = editor.dbErase, onCheckedChange = { editor.dbErase = it })
                            }
                        }
                    }
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(tr("Show mask"), color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f))
                        NegsSwitch(checked = editor.showDbMask, onCheckedChange = editor::toggleDbMask)
                    }
                    if (editor.get("io.scan_film").bool() == true) {
                        Text(
                            tr("Scanning directly: acts on scan light instead of print exposure."),
                            color = Palette.faint, fontSize = 11.sp,
                        )
                    }
                }
            }
            if (editor.dodgeBurn.isNotEmpty()) {
                item(key = "db-list-header") {
                    HorizontalDivider(color = Palette.line)
                    Row(Modifier.fillMaxWidth().padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            tr("Adjustments ({n})", "n" to editor.dodgeBurn.size),
                            color = Palette.fg, fontSize = 13.sp, fontWeight = FontWeight.Medium,
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            tr("Clear all"),
                            color = Palette.faint, fontSize = 12.sp,
                            modifier = Modifier.clickable { editor.clearDodgeBurn() }.padding(horizontal = 6.dp, vertical = 4.dp),
                        )
                    }
                }
                itemsIndexed(editor.dodgeBurn, key = { idx, _ -> "db-$idx" }) { idx, adj ->
                    val selected = idx == editor.selectedDbIndex
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(6.dp))
                            .background(if (selected) Palette.accent.copy(alpha = 0.14f) else Palette.field.copy(alpha = 0.5f))
                            .border(1.dp, if (selected) Palette.accent else Palette.line, RoundedCornerShape(6.dp))
                            .clickable { editor.selectDb(idx) }
                            .padding(end = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(
                            checked = adj.on,
                            onCheckedChange = { on -> editor.toggleDbEnabled(idx, on) },
                            colors = CheckboxDefaults.colors(checkedColor = Palette.accent, checkmarkColor = Palette.bg),
                        )
                        Text(
                            "${tr(adj.label)} · ${tr(adj.shape.kind.label)} (${Controls.format(adj.stops, 0.05)} EV)",
                            color = if (selected) Palette.fg else Palette.muted,
                            fontSize = 12.sp,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(onClick = { editor.removeDodgeBurn(idx) }, modifier = Modifier.size(30.dp)) {
                            Icon(Icons.Default.Close, tr("Remove"), tint = Palette.faint, modifier = Modifier.size(16.dp))
                        }
                    }
                }
            } else {
                item(key = "db-empty") {
                    OutlinedButton(onClick = { editor.addDodgeBurnEllipse(0.5 to 0.5, 0.25 to 0.25) }) {
                        Text(tr("Add oval mask"), color = Palette.fg, fontSize = 12.sp)
                    }
                }
            }
        }
    }
}
