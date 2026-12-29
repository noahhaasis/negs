package dev.negs.app.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.BatchNaming
import dev.negs.app.ExportConflict
import dev.negs.app.tr

/** Batch export options matching `docs/library.md` (naming pattern & collision policy). */
@Composable
fun BatchExportDialog(
    count: Int,
    onDismiss: () -> Unit,
    onStart: (BatchNaming, ExportConflict) -> Unit,
) {
    var naming by remember { mutableStateOf(BatchNaming.NameFilm) }
    var conflict by remember { mutableStateOf(ExportConflict.Number) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = Palette.panel,
        title = { Text(tr("Export {n} photos", "n" to count), style = NegsType.sectionTitle.copy(fontSize = 20.sp, lineHeight = 24.sp), color = Palette.fg) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(tr("File name"), color = Palette.muted, fontSize = 12.sp)
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        BatchNaming.entries.forEach { n ->
                            OutlinedChoiceChip(tr(n.label), naming == n, modifier = Modifier.weight(1f)) { naming = n }
                        }
                    }
                }
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(tr("If a file exists"), color = Palette.muted, fontSize = 12.sp)
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        ExportConflict.entries.forEach { c ->
                            OutlinedChoiceChip(tr(c.label), conflict == c) { conflict = c }
                        }
                    }
                }
                Text(
                    tr("Saves to Pictures/Negs."),
                    color = Palette.faint, fontSize = 11.sp,
                )
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(tr("Cancel"), color = Palette.muted) }
        },
        confirmButton = {
            Button(
                onClick = { onStart(naming, conflict) },
                colors = ButtonDefaults.buttonColors(containerColor = Palette.accent, contentColor = Palette.bg),
            ) {
                Text(tr("Export"))
            }
        },
    )
}
