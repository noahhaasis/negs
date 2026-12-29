package dev.negs.app.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.Editor
import dev.negs.app.I18n
import dev.negs.app.tr

/** Settings dialog: stock previews, catalog filters, film strip, engine cache, and language. */
@Composable
fun SettingsDialog(editor: Editor, onDismiss: () -> Unit) {
    val context = LocalContext.current
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(tr("Settings"), style = NegsType.sectionTitle.copy(fontSize = 20.sp, lineHeight = 24.sp), color = Palette.fg) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(18.dp)) {
                Column {
                    SwitchSetting(tr("Film and paper previews"), editor.stockPreviews, editor::chooseStockPreviews)
                    Hint(tr("Live preview tiles in Stock"))
                }
                Column {
                    SwitchSetting(tr("Performance mode"), editor.performanceMode, editor::choosePerformanceMode)
                    Hint(tr("Faster interactive edits at lower preview resolution"))
                }
                SwitchSetting(tr("Histogram"), editor.showHistogram, editor::chooseShowHistogram)
                Column {
                    Text(tr("Fotufilm films"), color = Palette.fg, fontSize = 14.sp)
                    listOf("all" to tr("All"), "datasheets" to tr("From datasheets"), "off" to tr("None")).forEach { (value, title) ->
                        Radio(title, editor.fotufilmFilms == value) { editor.chooseFotufilmFilms(value) }
                    }
                    Hint(tr("Datasheets hides sample-modeled films"))
                }
                Column {
                    SwitchSetting(tr("Show Negs-built films"), editor.showNegsBuilt, editor::chooseShowNegsBuilt)
                    Hint(tr("Includes beta datasheet profiles"))
                }
                Column {
                    SwitchSetting(tr("Film strip"), editor.showFilmStrip, editor::toggleFilmStrip)
                    Hint(tr("Thumbnail strip beneath the photo"))
                }
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(tr("Engine memory & cache"), color = Palette.fg, fontSize = 14.sp)
                    editor.engineStatsText?.let { stats ->
                        Hint(stats)
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedChoiceChip(tr("Check memory"), selected = false, onClick = editor::refreshEngineStats)
                        OutlinedChoiceChip(tr("Clear caches"), selected = false, onClick = editor::clearEngineCaches)
                    }
                }
                Column {
                    Text(tr("Language"), color = Palette.fg, fontSize = 14.sp)
                    I18n.LANGUAGES.forEach { (value, title) ->
                        Radio(title, I18n.lang == value) { I18n.choose(context, value) }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(tr("Done"), color = Palette.accent) } },
        containerColor = Palette.panel,
    )
}

@Composable
private fun SwitchSetting(title: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(title, color = Palette.fg, fontSize = 14.sp, modifier = Modifier.weight(1f))
        NegsSwitch(checked = checked, onCheckedChange = onChange)
    }
}

@Composable
private fun Radio(title: String, selected: Boolean, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick), verticalAlignment = Alignment.CenterVertically) {
        RadioButton(
            selected = selected, onClick = onClick,
            colors = RadioButtonDefaults.colors(selectedColor = Palette.accent, unselectedColor = Palette.muted),
        )
        Text(title, color = Palette.fg, fontSize = 13.sp)
    }
}

@Composable
private fun Hint(text: String) {
    Text(text, color = Palette.faint, fontSize = 11.sp, lineHeight = 15.sp, modifier = Modifier.padding(top = 2.dp))
}
