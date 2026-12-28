package dev.negs.app.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.StarBorder
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
import dev.negs.app.Action
import dev.negs.app.BorderControl
import dev.negs.app.BorderField
import dev.negs.app.BorderSettings
import dev.negs.app.BorderStyle
import dev.negs.app.Choice
import dev.negs.app.ColorFilters
import dev.negs.app.Control
import dev.negs.app.Controls
import dev.negs.app.Editor
import dev.negs.app.ExposureOffset
import dev.negs.app.Group
import dev.negs.app.HelpTexts
import dev.negs.app.LENS_CORRECTION
import dev.negs.app.LabScan
import dev.negs.app.LensSwitch
import dev.negs.app.MatchNote
import dev.negs.app.MatchSwitch
import dev.negs.app.Section
import dev.negs.app.Slider
import dev.negs.app.Stock
import dev.negs.app.StockLane
import dev.negs.app.Toggle
import dev.negs.app.bool
import dev.negs.app.json
import dev.negs.app.labScanActive
import dev.negs.app.labScanner
import dev.negs.app.number
import dev.negs.app.outputEntry
import dev.negs.app.outputName
import dev.negs.app.scansFilm
import dev.negs.app.text
import dev.negs.app.tr
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.serialization.json.JsonNull

/** The sheet's tabs and their contents (web/app.js TABS, buildControls). */
object Inspector {
    private val sections = Controls.PREP + Controls.LAB + Controls.OUTPUT
    private val VIGNETTE_SHAPE_PATHS = setOf("vignette.midpoint", "vignette.roundness", "vignette.feather")

    fun tabs(editor: Editor): List<String> {
        val order = listOf("Prep", "Stock") + (Controls.LAB + Controls.OUTPUT).map { it.tab } + "Presets"
        return order.distinct().filter { tab ->
            // Scan's sections are all advanced: it shows with them, or once changed.
            tab != "Scan" || editor.advanced || editor.edit.labScanActive ||
                sections.filter { it.tab == "Scan" && !it.lab }.any { s -> s.groups.any { g -> g.controls.any { modified(editor, it) } } }
        }
    }

    @Composable
    fun Content(editor: Editor, tab: String, modifier: Modifier, newPreset: () -> Unit) {
        val catalog = editor.catalog
        if (catalog == null) {
            Box(modifier)
            return
        }
        if (tab == "Presets") {
            PresetsPane(editor, modifier, newPreset)
            return
        }
        val open = remember { mutableStateMapOf<String, Boolean>() }
        var helpDialog by remember { mutableStateOf<Pair<String, String>?>(null) }
        val showHelp: (String, String) -> Unit = { title, body -> helpDialog = title to body }

        LazyColumn(modifier.fillMaxWidth(), contentPadding = PaddingValues(bottom = 24.dp)) {
            if (tab == "Stock") stockItems(editor, showHelp)
            else sections.filter { it.tab == tab && (!it.raw || editor.raw) && (!it.lab || editor.edit.labScanActive) }.forEach { section -> sectionItems(editor, section, open, showHelp) }
        }

        editor.pickingColor?.let { ColorDialog(editor, it) }

        helpDialog?.let { (title, body) ->
            AlertDialog(
                onDismissRequest = { helpDialog = null },
                title = { Text(title, color = Palette.fg, fontSize = 16.sp, fontWeight = FontWeight.SemiBold) },
                text = { Text(tr(body), color = Palette.muted, fontSize = 14.sp, lineHeight = 20.sp) },
                confirmButton = { TextButton(onClick = { helpDialog = null }) { Text(tr("OK"), color = Palette.accent) } },
                containerColor = Palette.panel,
            )
        }
    }

    private fun LazyListScope.sectionItems(
        editor: Editor, section: Section, open: MutableMap<String, Boolean>, showHelp: (String, String) -> Unit,
    ) {
        val lab = editor.edit.labScanActive
        // Nothing is printed while the film is scanned, by a scanner or directly.
        val skipped = section.print && (lab || editor.edit.scansFilm)
        val loose = section.controls.filter { shows(editor, it, basic = !it.advanced) }
        // Scan's other groups are all advanced: no title over nothing.
        if (loose.isEmpty() && section.groups.none { groupShows(editor, it) }) return
        item(key = "h:${section.title}") {
            Text(
                tr(section.title).uppercase(), color = Palette.faint, fontSize = 11.sp, fontWeight = FontWeight.SemiBold,
                letterSpacing = 0.7.sp, modifier = Modifier.padding(start = 14.dp, end = 14.dp, top = 14.dp, bottom = 6.dp),
            )
        }
        val footer = section.footer.takeIf { skipped } ?: section.scanFooter.takeIf { lab }
        if (footer != null) {
            item(key = "f:${section.title}") {
                Text(tr(footer), color = Palette.muted, fontSize = 12.sp, modifier = Modifier.padding(horizontal = 14.dp, vertical = 4.dp))
            }
        }
        items(loose, key = { "c:${section.title}:${it.label}:${(it as? Slider)?.path ?: ""}" }) { control ->
            Box(Modifier.padding(horizontal = 14.dp, vertical = 4.dp)) { ControlRow(editor, control, enabled = !skipped, showHelp = showHelp) }
        }
        for (group in section.groups) {
            if (!groupShows(editor, group)) continue
            val id = "${section.title}/${group.title}"
            val unused = skipped || lab && group.labSkips
            item(key = "g:$id") {
                GroupHeader(editor, group, open[id] ?: group.open, enabled = !unused, showHelp = showHelp) { open[id] = !(open[id] ?: group.open) }
            }
            if (open[id] ?: group.open) {
                val shown = group.controls.withIndex().filter { (i, c) -> shows(editor, c, basic = i < group.basic) }.map { it.value }
                val active = group.enable == null || editor.get(group.enable).bool() == true
                items(shown, key = { "c:$id:${it.label}:${pathOf(it)}" }) { control ->
                    Box(Modifier.padding(start = 32.dp, end = 14.dp, top = 4.dp, bottom = 4.dp)) {
                        ControlRow(editor, control, enabled = active && !unused, showHelp = showHelp)
                    }
                }
            }
        }
        item(key = "d:${section.title}") { HorizontalDivider(color = Palette.line, modifier = Modifier.padding(top = 8.dp)) }
    }

    private fun pathOf(c: Control) = when (c) {
        is Slider -> c.path
        is Toggle -> c.path
        is Choice -> c.path
        is StockLane -> "${c.path}.${c.index}"
        is ColorFilters -> c.path
        is BorderControl -> c.field.name
        is Action -> c.action
        is LensSwitch -> LENS_CORRECTION
        is MatchSwitch -> "match"
        is ExposureOffset -> "prep.exposure_ev"
        is MatchNote -> "match-note"
    }

    private fun modified(editor: Editor, c: Control): Boolean = when (c) {
        is Slider -> editor.isModified(c.path)
        is Toggle -> editor.isModified(c.path)
        is LensSwitch -> editor.isModified(LENS_CORRECTION)
        is Choice -> editor.isModified(c.path)
        is ColorFilters -> editor.isModified(c.path)
        is StockLane -> editor.get(c.path) != null
        is ExposureOffset -> abs(editor.exposureOffset()) > 1e-6
        else -> false
    }

    /** Without Advanced controls: the basics, and whatever was changed. */
    private fun shows(editor: Editor, c: Control, basic: Boolean): Boolean {
        val path = c.whenPath
        if (path != null) {
            val value = editor.get(path)
            if (c.whenValue != null) { if (value.text() != c.whenValue) return false } else if (value.bool() != true) return false
        }
        if (c is StockLane && editor.filmIsBW() && c.bw == null) return false
        if (c is Slider && c.colorOnly && editor.filmIsBW()) return false
        if (c is BorderControl && c.styles.isNotEmpty() && editor.border.style !in c.styles) return false
        if (c is MatchSwitch && !editor.raw) return false
        if (c is LensSwitch && !editor.lensSupported) return false
        if (c is MatchNote) return editor.matchNote() != null
        // While matched the meter only sets where the highlight limit
        // starts: Auto exposure shows with matching off, or once changed.
        if (c is Toggle && c.path == "camera.auto_exposure" || c is Choice && c.path == "camera.auto_exposure_method") {
            if (editor.matchActive() && !editor.isModified("camera.auto_exposure") && !editor.isModified("camera.auto_exposure_method")) return false
        }
        return editor.advanced || basic || modified(editor, c)
    }

    private fun groupShows(editor: Editor, group: Group): Boolean {
        if (group.colorFilter) {
            return editor.filmIsBW() || (editor.get("camera.color_filter").text() ?: "none") != "none"
        }
        val enabled = group.enable?.let { editor.isModified(it) } ?: false
        return editor.advanced || group.basic > 0 || enabled || group.controls.any { modified(editor, it) }
    }

    @Composable
    private fun HelpIcon(title: String, help: String?, showHelp: (String, String) -> Unit) {
        if (help == null) return
        Box(
            Modifier.clip(CircleShape)
                .clickable { showHelp(title, help) }
                .padding(4.dp),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Outlined.Info,
                contentDescription = tr("About {label}", "label" to title),
                tint = Palette.faint,
                modifier = Modifier.size(15.dp),
            )
        }
    }

    @Composable
    private fun GroupHeader(
        editor: Editor, group: Group, expanded: Boolean, enabled: Boolean,
        showHelp: (String, String) -> Unit, toggle: () -> Unit,
    ) {
        val title = tr(group.title)
        Row(
            Modifier.fillMaxWidth().clickable(onClick = toggle).padding(horizontal = 14.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(if (expanded) Icons.Default.ExpandLess else Icons.Default.ExpandMore, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
            Text(
                title, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, color = if (enabled) Color.Unspecified else Palette.faint,
                modifier = Modifier.padding(start = 6.dp),
            )
            HelpIcon(title, group.helpText(), showHelp)
            Spacer(Modifier.weight(1f))
            val enable = group.enable
            if (enable != null) {
                Switch(
                    checked = editor.get(enable).bool() == true, enabled = enabled,
                    onCheckedChange = { editor.set(enable, it.json()) },
                    colors = switchColors(),
                )
            } else Spacer(Modifier.height(48.dp))
        }
    }

    @Composable
    private fun switchColors() = SwitchDefaults.colors(
        checkedThumbColor = Palette.bg, checkedTrackColor = Palette.accent,
        uncheckedThumbColor = Palette.muted, uncheckedTrackColor = Palette.field, uncheckedBorderColor = Palette.line,
    )

    @Composable
    private fun ControlRow(editor: Editor, c: Control, enabled: Boolean, showHelp: (String, String) -> Unit) {
        val help = c.helpText(matched = editor.matchActive())
        when (c) {
            is Slider -> {
                val vignetteActive = c.path !in VIGNETTE_SHAPE_PATHS || abs(editor.get("vignette.amount").number() ?: 0.0) > 1e-6
                // A lab scanner setting left unset shows the scanner's own for this film.
                val scanner = LabScan.hasDefault(c.path)
                val default = if (scanner) LabScan.default(editor.currentFilm(), editor.edit.labScanner, c.path)
                else editor.defaultValue(c.path).number()
                SliderRow(
                    tr(c.label), editor.get(c.path).number() ?: default ?: c.min,
                    c.min, c.max, c.step, enabled && vignetteActive && LabScan.applies(c.path, editor.edit, editor.currentFilm()),
                    editor.isModified(c.path),
                    help = help, showHelp = showHelp,
                    onReset = {
                        if (scanner) editor.set(c.path, JsonNull) else editor.defaultValue(c.path)?.let { editor.set(c.path, it) }
                    },
                    onChange = { v, moving -> editor.set(c.path, v.json(), moving) },
                    onDone = editor::settle,
                )
            }
            is StockLane -> {
                val defaults = editor.stockDefaults(c.path)
                SliderRow(
                    tr(if (editor.filmIsBW()) c.bw ?: c.label else c.label),
                    editor.stockValues(c.path).getOrNull(c.index) ?: 0.0, c.min, c.max, c.step, enabled,
                    editor.get(c.path) != null,
                    help = help, showHelp = showHelp,
                    onReset = { defaults.getOrNull(c.index)?.let { editor.setStock(c.path, c.index, it, false) } },
                    onChange = { v, moving -> editor.setStock(c.path, c.index, v, moving) },
                    onDone = editor::settle,
                )
            }
            is Toggle -> SwitchRow(tr(c.label), editor.get(c.path).bool() == true, enabled, help, showHelp) { editor.set(c.path, it.json()) }
            is Choice -> ChoiceRow(tr(c.label), editor.get(c.path).text() ?: "", c.options, enabled, help, showHelp) { editor.set(c.path, it.json()) }
            is Action -> Row(verticalAlignment = Alignment.CenterVertically) {
                OutlinedButton(onClick = editor::balancePrint, enabled = enabled && !editor.balancing) {
                    Text(if (editor.balancing) tr("Balancing…") else tr(c.label), color = if (enabled) Palette.fg else Palette.faint)
                }
                Spacer(Modifier.width(4.dp))
                HelpIcon(tr(c.label), help, showHelp)
            }
            is ColorFilters -> ColorFilterRow(editor, c.path, enabled)
            is BorderControl -> BorderRow(editor, c, showHelp)
            is LensSwitch -> {
                val about = editor.databaseLens?.let { tr(c.databaseHelp, "lens" to it) } ?: help
                SwitchRow(tr(c.label), editor.get(LENS_CORRECTION).bool() == true, enabled, about, showHelp, editor::setLensCorrection)
            }
            is MatchSwitch -> SwitchRow(tr(c.label), editor.match != null, enabled, help, showHelp) { editor.setMatch(it) }
            is ExposureOffset -> SliderRow(
                tr(c.label), editor.exposureOffset(), -3.0, 3.0, 0.05, enabled, modified(editor, c),
                help = help, showHelp = showHelp,
                onReset = { editor.setExposureOffset(0.0, false) },
                onChange = { v, moving -> editor.setExposureOffset(v, moving) },
                onDone = editor::settle,
            )
            is MatchNote -> Text(editor.matchNote() ?: "", color = Palette.faint, fontSize = 12.sp)
        }
    }

    @OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
    @Composable
    private fun SliderRow(
        label: String, value: Double, min: Double, max: Double, step: Double, enabled: Boolean, modified: Boolean,
        help: String? = null, showHelp: ((String, String) -> Unit)? = null,
        onReset: () -> Unit, onChange: (Double, Boolean) -> Unit, onDone: () -> Unit, resettable: Boolean = true,
    ) {
        Column(Modifier.fillMaxWidth().alpha(if (enabled) 1f else 0.45f)) {
            // A fixed height, and Reset's slot kept while hidden, so the first
            // change doesn't grow the row or slide the value along.
            Row(Modifier.height(28.dp), verticalAlignment = Alignment.CenterVertically) {
                // Double tap the name to reset, as on desktop.
                Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        label, color = if (modified) Palette.fg else Palette.muted, fontSize = 13.sp,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false).combinedClickable(onClick = {}, onDoubleClick = onReset),
                    )
                    if (help != null && showHelp != null) HelpIcon(label, help, showHelp)
                }
                Text(
                    Controls.format(value, step), color = Palette.muted, fontSize = 12.sp,
                    style = LocalTextStyle.current.copy(fontFeatureSettings = "tnum"),
                )
                if (resettable) {
                    Text(
                        tr("Reset"), color = Palette.faint, fontSize = 11.sp, lineHeight = 14.sp,
                        modifier = Modifier.alpha(if (modified && enabled) 1f else 0f)
                            .clickable(enabled = modified && enabled, onClick = onReset)
                            .padding(horizontal = 8.dp, vertical = 6.dp),
                    )
                }
            }
            Slider(
                value = value.toFloat().coerceIn(min.toFloat(), max.toFloat()),
                onValueChange = { onChange(Controls.snap(it.toDouble(), min, max, step), true) },
                onValueChangeFinished = onDone,
                valueRange = min.toFloat()..max.toFloat(),
                enabled = enabled,
                colors = SliderDefaults.colors(thumbColor = Palette.fg, activeTrackColor = Palette.accent, inactiveTrackColor = Palette.field),
                modifier = Modifier.height(32.dp),
            )
        }
    }

    @Composable
    private fun SwitchRow(
        label: String, checked: Boolean, enabled: Boolean,
        help: String? = null, showHelp: ((String, String) -> Unit)? = null,
        onChange: (Boolean) -> Unit,
    ) {
        Row(Modifier.fillMaxWidth().alpha(if (enabled) 1f else 0.45f), verticalAlignment = Alignment.CenterVertically) {
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                Text(label, color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f, fill = false))
                if (help != null && showHelp != null) HelpIcon(label, help, showHelp)
            }
            Switch(checked, onChange, enabled = enabled, colors = switchColors())
        }
    }

    @Composable
    private fun ChoiceRow(
        label: String, value: String, options: List<String>, enabled: Boolean,
        help: String? = null, showHelp: ((String, String) -> Unit)? = null,
        onChange: (String) -> Unit,
    ) {
        var open by remember { mutableStateOf(false) }
        Row(Modifier.fillMaxWidth().alpha(if (enabled) 1f else 0.45f), verticalAlignment = Alignment.CenterVertically) {
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                Text(label, color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f, fill = false))
                if (help != null && showHelp != null) HelpIcon(label, help, showHelp)
            }
            Box {
                OutlinedButton(onClick = { open = true }, enabled = enabled) { Text(tr(Controls.optionTitle(value)), color = Palette.fg) }
                DropdownMenu(open, onDismissRequest = { open = false }) {
                    options.forEach { option ->
                        DropdownMenuItem(text = { Text(tr(Controls.optionTitle(option))) }, onClick = { onChange(option); open = false })
                    }
                }
            }
        }
    }

    @OptIn(ExperimentalLayoutApi::class)
    @Composable
    private fun ColorFilterRow(editor: Editor, path: String, enabled: Boolean) {
        val current = editor.get(path).text() ?: "none"
        val glasses = editor.catalog?.colorFilters.orEmpty()
        val bw = editor.filmIsBW()
        val stops = editor.currentFilm()?.colorFilterStops?.get(current)
        Column {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Chip(tr("None"), current == "none", enabled, null) { editor.set(path, "none".json()) }
                glasses.forEach { g -> Chip(tr(g.name), current == g.key, enabled, Color(g.colour)) { editor.set(path, g.key.json()) } }
            }
            val effect = Controls.COLOR_FILTER_EFFECTS[current]?.let { tr(it) } ?: ""
            if (effect.isNotEmpty()) {
                val suffix = if (bw && stops != null && stops > 0.0) " (+${Controls.format(stops, 0.1)} EV)" else ""
                Text(
                    effect + suffix, color = Palette.faint, fontSize = 12.sp,
                    modifier = Modifier.padding(top = 6.dp),
                )
            }
            if (bw && stops != null && stops > 0.0) {
                val filmName = editor.currentFilm()?.name ?: editor.edit.film
                val autoExp = editor.get("camera.auto_exposure").bool() == true || editor.matchActive()
                val formatted = Controls.format(stops, 0.1)
                val singular = abs(stops - 1.0) < 0.05
                val factorNote = when {
                    autoExp && singular -> tr("Takes {stops} stop on {film}; auto exposure gives it.", "stops" to formatted, "film" to filmName)
                    autoExp -> tr("Takes {stops} stops on {film}; auto exposure gives it.", "stops" to formatted, "film" to filmName)
                    singular -> tr("Takes {stops} stop on {film}.", "stops" to formatted, "film" to filmName)
                    else -> tr("Takes {stops} stops on {film}.", "stops" to formatted, "film" to filmName)
                }
                Text(factorNote, color = Palette.muted, fontSize = 11.sp, modifier = Modifier.padding(top = 4.dp))
            }
            if (!bw && current != "none") {
                Text(
                    tr("Taking filters are made for black-and-white film. On colour film this one tints the whole photograph."),
                    color = Palette.accent, fontSize = 12.sp, modifier = Modifier.padding(top = 6.dp),
                )
            }
        }
    }

    @Composable
    private fun Chip(label: String, selected: Boolean, enabled: Boolean, swatch: Color?, onClick: () -> Unit) {
        Row(
            Modifier.clip(RoundedCornerShape(14.dp))
                .border(1.dp, if (selected) Palette.accent else Palette.line, RoundedCornerShape(14.dp))
                .background(if (selected) Palette.accent.copy(alpha = .15f) else Palette.field)
                .clickable(enabled = enabled, onClick = onClick)
                .padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (swatch != null) {
                Box(Modifier.size(12.dp).clip(CircleShape).background(swatch))
                Spacer(Modifier.width(6.dp))
            }
            Text(label, fontSize = 12.sp, color = if (selected) Palette.fg else Palette.muted)
        }
    }

    @OptIn(ExperimentalLayoutApi::class)
    @Composable
    private fun BorderRow(editor: Editor, c: BorderControl, showHelp: (String, String) -> Unit) {
        val b = editor.border
        val on = b.enabled
        val label = tr(c.label)
        val help = c.helpText()
        Column(Modifier.fillMaxWidth()) {
            when (c.field) {
                BorderField.Enabled -> SwitchRow(label, b.enabled, true, help, showHelp) { v -> editor.updateBorder { it.copy(enabled = v) } }
                BorderField.Style -> {
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(bottom = 6.dp)) {
                        Text(label, color = Palette.muted, fontSize = 13.sp)
                        HelpIcon(label, help, showHelp)
                    }
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        BorderStyle.entries.forEach { s -> Chip(tr(s.title), b.style == s, on, null) { editor.updateBorder { it.copy(style = s) } } }
                    }
                }
                BorderField.Width -> PercentRow(label, b.width, 0.0, 15.0, on, help = help, showHelp = showHelp) { v -> editor.updateBorder { it.copy(width = v) } }
                BorderField.FilmWidth -> PercentRow(label, b.filmWidth, 0.0, 15.0, on, help = help, showHelp = showHelp) { v -> editor.updateBorder { it.copy(filmWidth = v) } }
                BorderField.Line -> PercentRow(label, b.line, 0.05, 2.0, on, step = 0.05, help = help, showHelp = showHelp) { v -> editor.updateBorder { it.copy(line = v) } }
                BorderField.Color -> SwatchRow(label, b.color, on, help, showHelp, { editor.pickingColor = c.field }) { v -> editor.updateBorder { it.copy(color = v) } }
                BorderField.LineColor -> SwatchRow(label, b.lineColor, on, help, showHelp, { editor.pickingColor = c.field }) { v -> editor.updateBorder { it.copy(lineColor = v) } }
                BorderField.Instagram -> SwitchRow(label, b.instagram, on, help, showHelp) { v -> editor.updateBorder { it.copy(instagram = v) } }
                BorderField.Export -> SwitchRow(label, b.export, on, help, showHelp) { v -> editor.updateBorder { it.copy(export = v) } }
            }
            val size = editor.outputSize()
            if (c.field == BorderField.Style && on && size != null && !b.fits(size.first, size.second)) {
                Text(
                    tr("The 35mm strip needs a 3:2 or 3:4 photograph. Crop it to one of those to see it."),
                    color = Palette.faint, fontSize = 12.sp, modifier = Modifier.padding(top = 6.dp),
                )
            }
        }
    }

    /** A border width: a fraction of the long edge, shown in percent. */
    @Composable
    private fun PercentRow(
        label: String, fraction: Double, min: Double, max: Double, enabled: Boolean, step: Double = 0.1,
        help: String? = null, showHelp: ((String, String) -> Unit)? = null, onChange: (Double) -> Unit,
    ) {
        SliderRow(
            label, fraction * 100, min, max, step, enabled, false,
            help = help, showHelp = showHelp,
            onReset = {}, onChange = { v, _ -> onChange(v / 100) }, onDone = {}, resettable = false,
        )
    }

    @Composable
    private fun swatchDescription(rgb: Int): String = when (rgb and 0xFFFFFF) {
        0xFFFFFF -> tr("White")
        0x000000 -> tr("Black")
        0xF5EFE6 -> tr("Warm")
        0xEDE4D3 -> tr("Cream")
        0xF2EEE6 -> tr("Paper white")
        0x808080 -> tr("Grey")
        else -> BorderSettings.hex(rgb)
    }

    /** The named colours and Custom, under the label so they fit a 360 dp phone. */
    @OptIn(ExperimentalLayoutApi::class)
    @Composable
    private fun SwatchRow(
        label: String, value: Int, enabled: Boolean,
        help: String?, showHelp: (String, String) -> Unit,
        onCustom: () -> Unit, onChange: (Int) -> Unit,
    ) {
        val custom = value !in BorderSettings.SWATCHES
        Column(Modifier.fillMaxWidth().alpha(if (enabled) 1f else 0.45f)) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(bottom = 6.dp)) {
                Text(label, color = Palette.muted, fontSize = 13.sp)
                if (help != null) HelpIcon(label, help, showHelp)
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                BorderSettings.SWATCHES.forEach { rgb ->
                    Swatch(rgb, rgb == value, enabled, swatchDescription(rgb)) { onChange(rgb) }
                }
                val name = if (custom) "${tr("Custom")}, ${BorderSettings.hex(value).uppercase()}" else tr("Custom")
                Swatch(value.takeIf { custom }, custom, enabled, name, onCustom)
            }
        }
    }

    /** A colour's circle; without one ([rgb] null), a plus. */
    @Composable
    private fun Swatch(rgb: Int?, chosen: Boolean, enabled: Boolean, description: String, onClick: () -> Unit) {
        Box(
            Modifier.size(28.dp).clip(CircleShape)
                .background(rgb?.let { swatchColor(it) } ?: Palette.field)
                .border(2.dp, if (chosen) Palette.accent else Palette.line, CircleShape)
                .semantics { contentDescription = description }
                .selectable(selected = chosen, enabled = enabled, role = Role.RadioButton, onClick = onClick),
            contentAlignment = Alignment.Center,
        ) {
            if (rgb == null) Icon(Icons.Filled.Add, null, tint = Palette.muted, modifier = Modifier.size(16.dp))
        }
    }

    private fun swatchColor(rgb: Int) = Color(0xFF000000 or rgb.toLong())

    /** Any colour for the mat or the line: a preview, its hex and three sliders; Done is one undo step. */
    @Composable
    private fun ColorDialog(editor: Editor, field: BorderField) {
        val line = field == BorderField.LineColor
        val start = if (line) editor.border.lineColor else editor.border.color
        var rgb by rememberSaveable(field) { mutableStateOf(start) }
        var text by rememberSaveable(field) { mutableStateOf(BorderSettings.hex(start).uppercase()) }
        val valid = BorderSettings.parseHex(text) != null
        val close = { editor.pickingColor = null }
        val done = {
            BorderSettings.parseHex(text)?.let { picked ->
                editor.updateBorder { if (line) it.copy(lineColor = picked) else it.copy(color = picked) }
                close()
            }
        }
        AlertDialog(
            onDismissRequest = close,
            // Tall enough for the keyboard to cover Done: it keeps above it and scrolls.
            modifier = Modifier.safeDrawingPadding(),
            properties = DialogProperties(decorFitsSystemWindows = false),
            title = { Text(tr(if (line) "Line color" else "Color")) },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    Box(
                        Modifier.fillMaxWidth().height(48.dp).clip(RoundedCornerShape(6.dp))
                            .background(swatchColor(rgb)).border(1.dp, Palette.line, RoundedCornerShape(6.dp)),
                    )
                    OutlinedTextField(
                        text,
                        onValueChange = { typed ->
                            text = typed.take(7)
                            BorderSettings.parseHex(text)?.let { rgb = it }
                        },
                        label = { Text(tr("Hex")) }, singleLine = true, isError = !valid,
                        keyboardOptions = KeyboardOptions(
                            capitalization = KeyboardCapitalization.Characters, autoCorrectEnabled = false,
                            keyboardType = KeyboardType.Ascii, imeAction = ImeAction.Done,
                        ),
                        keyboardActions = KeyboardActions(onDone = { done() }),
                        modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
                    )
                    if (!valid) Text(tr("Six hex digits, such as #EDE4D3."), color = Palette.danger, fontSize = 12.sp, modifier = Modifier.padding(top = 4.dp))
                    listOf(tr("Red") to 16, tr("Green") to 8, tr("Blue") to 0).forEach { (name, shift) ->
                        SliderRow(
                            name, ((rgb shr shift) and 0xFF).toDouble(), 0.0, 255.0, 1.0, true, false,
                            onReset = {}, onDone = {}, resettable = false,
                            onChange = { v, _ ->
                                rgb = (rgb and (0xFF shl shift).inv()) or (v.roundToInt() shl shift)
                                text = BorderSettings.hex(rgb).uppercase()
                            },
                        )
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { done() }, enabled = valid) {
                    Text(tr("Done"), fontWeight = FontWeight.SemiBold, color = if (valid) Palette.accent else Palette.faint)
                }
            },
            dismissButton = { TextButton(onClick = close) { Text(tr("Cancel"), color = Palette.fg) } },
            containerColor = Palette.panel,
        )
    }

    // ---- Stock --------------------------------------------------------------

    private fun LazyListScope.stockItems(editor: Editor, showHelp: (String, String) -> Unit) {
        val catalog = editor.catalog ?: return
        item(key = "search") { StockSearch(editor) }
        val query = editor.stockQuery.trim().lowercase()
        fun matching(stocks: List<Stock>) = if (query.isEmpty()) stocks else stocks.filter { query in it.name.lowercase() }
        // The favourites first, in the order starred, and not while searching;
        // each stays in its group too (web/stocks.js).
        fun withFavorites(groups: List<Pair<String, List<Stock>>>, starred: List<String>): List<Pair<String, List<Stock>>> {
            if (query.isNotEmpty()) return groups.map { it.first to matching(it.second) }
            val listed = groups.flatMap { it.second }.associateBy { it.id }
            val favorites = starred.mapNotNull { listed[it] }
            return listOf(FAVORITES to favorites) + groups
        }
        val film = editor.currentFilm()
        val slide = film?.positive == true
        // What the film is shown on, chosen in the paper list.
        val output = editor.edit.outputEntry(slide)
        val printed = !editor.edit.labScanActive && !editor.edit.scansFilm

        stockGrid(
            title = "Film",
            groups = withFavorites(catalog.filmGroups(editor.edit.film, editor.fotufilmFilms, editor.showNegsBuilt), editor.favoriteFilms),
            editor = editor,
            help = HelpTexts.FILM,
            showHelp = showHelp,
            chosen = editor.edit.film,
            summary = film?.name ?: editor.edit.film,
            headerExtras = {
                val devTimes = film?.developmentTimes.orEmpty()
                if (devTimes.size > 1) {
                    item(key = "film-dev-time") {
                        DevelopmentTimeRow(
                            label = tr("Development time"),
                            current = editor.get("film_render.development_time").number(),
                            times = devTimes,
                            help = HelpTexts.forPath("film_render.development_time"),
                            showHelp = showHelp,
                            onSelect = editor::setFilmDevelopmentTime,
                        )
                    }
                }
                // A negative's is the paper list's Raw negative.
                if (slide) {
                    item(key = "scan-film") {
                        Box(Modifier.padding(horizontal = 14.dp, vertical = 2.dp)) {
                            SwitchRow(
                                label = tr("Scan film directly"),
                                checked = editor.edit.scansFilm,
                                enabled = true,
                                help = HelpTexts.forPath("io.scan_film"),
                                showHelp = showHelp,
                                onChange = editor::setScanFilm,
                            )
                        }
                    }
                }
            },
        ) { editor.chooseFilm(it.id) }

        val paper = editor.currentPaper()
        // The scanners first; searched by name, or all by "scanner".
        val scanners = LabScan.entries(slide).filter { query.isEmpty() || query in it.name.lowercase() || query in "scanner" }
        stockGrid(
            title = "Paper",
            groups = listOf(SCANNERS to scanners) +
                withFavorites(catalog.paperGroups(editor.edit.paper, editor.showNegsBuilt), editor.favoritePapers),
            editor = editor,
            help = HelpTexts.PAPER,
            showHelp = showHelp,
            chosen = output,
            summary = editor.edit.outputName(catalog),
            headerExtras = {
                val devTimes = paper?.developmentTimes.orEmpty()
                if (printed && devTimes.size > 1) {
                    item(key = "paper-dev-time") {
                        DevelopmentTimeRow(
                            label = tr("Print development time"),
                            current = editor.get("print_render.development_time").number(),
                            times = devTimes,
                            help = HelpTexts.forPath("print_render.development_time"),
                            showHelp = showHelp,
                            onSelect = editor::setPaperDevelopmentTime,
                        )
                    }
                }
            },
        ) { editor.choosePaper(it.id) }
    }

    @Composable
    private fun DevelopmentTimeRow(
        label: String, current: Double?, times: List<Double>,
        help: String?, showHelp: (String, String) -> Unit, onSelect: (Double?) -> Unit,
    ) {
        var open by remember { mutableStateOf(false) }
        val display = if (current == null) tr("Profile default") else tr("{n} min", "n" to Controls.format(current, 0.01))
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                Text(label, color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f, fill = false))
                HelpIcon(label, help, showHelp)
            }
            Box {
                OutlinedButton(onClick = { open = true }, contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp)) {
                    Text(display, color = Palette.fg, fontSize = 13.sp)
                }
                DropdownMenu(open, onDismissRequest = { open = false }) {
                    DropdownMenuItem(
                        text = { Text(tr("Profile default")) },
                        onClick = { onSelect(null); open = false },
                    )
                    times.forEach { t ->
                        DropdownMenuItem(
                            text = { Text(tr("{n} min", "n" to Controls.format(t, 0.01))) },
                            onClick = { onSelect(t); open = false },
                        )
                    }
                }
            }
        }
    }

    @Composable
    private fun StockSearch(editor: Editor) {
        OutlinedTextField(
            value = editor.stockQuery, onValueChange = { editor.stockQuery = it },
            placeholder = { Text(tr("Search films and papers"), color = Palette.faint, fontSize = 13.sp) },
            singleLine = true, keyboardOptions = KeyboardOptions.Default,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 8.dp),
            textStyle = androidx.compose.ui.text.TextStyle(fontSize = 13.sp, color = Palette.fg),
        )
    }

    private const val COLUMNS = 3
    /** The favourites' group, ahead of the others. */
    private const val FAVORITES = "★ Favorites"
    /** The lab scanners' group, ahead of the favourites. */
    private const val SCANNERS = "Lab Scanners"

    private fun LazyListScope.stockGrid(
        title: String, groups: List<Pair<String, List<Stock>>>, editor: Editor,
        help: String?, showHelp: (String, String) -> Unit,
        /** The chosen entry's id, and what the title's line calls it. */
        chosen: String?, summary: String,
        headerExtras: LazyListScope.() -> Unit = {},
        choose: (Stock) -> Unit,
    ) {
        if (groups.all { it.second.isEmpty() }) return
        item(key = "t:$title") {
            val translated = tr(title)
            Row(Modifier.padding(start = 14.dp, end = 14.dp, top = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(translated, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
                HelpIcon(translated, help, showHelp)
                Spacer(Modifier.weight(1f))
                Text(summary, color = Palette.muted, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        headerExtras()
        for ((group, stocks) in groups) {
            if (stocks.isEmpty()) continue
            item(key = "gt:$title:$group") {
                Text(
                    when (group) {
                        FAVORITES -> "★ " + tr("Favorites")
                        SCANNERS -> tr("Lab Scanners")
                        else -> tr(group)
                    }.uppercase(),
                    color = Palette.faint, fontSize = 11.sp, fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.padding(start = 14.dp, top = 12.dp, bottom = 6.dp),
                )
            }
            if (editor.stockPreviews) {
                items(stocks.chunked(COLUMNS), key = { row -> "r:$title:$group:" + row.joinToString { it.id } }) { row ->
                    Row(Modifier.padding(horizontal = 14.dp, vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        row.forEach { stock -> StockTile(editor, stock, stock.id == chosen, Modifier.weight(1f), choose) }
                        repeat(COLUMNS - row.size) { Spacer(Modifier.weight(1f)) }
                    }
                }
            } else {
                items(stocks, key = { "s:$title:$group:${it.id}" }) { stock -> StockRow(editor, stock, stock.id == chosen, choose) }
            }
        }
    }

    /** Without previews (Settings › Film and paper previews): the stock by name, as the web's menus list it. */
    @OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
    @Composable
    private fun StockRow(editor: Editor, stock: Stock, selected: Boolean, choose: (Stock) -> Unit) {
        // A lab scanner is no stock to star.
        val star = !LabScan.isEntry(stock.id)
        val favorite = editor.isFavorite(stock)
        Row(
            Modifier.fillMaxWidth().height(40.dp)
                .combinedClickable(onClick = { choose(stock) }, onLongClick = if (star) ({ editor.toggleFavorite(stock) }) else null)
                .background(if (selected) Palette.accent.copy(alpha = .15f) else Color.Transparent)
                .padding(start = 14.dp, end = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                stock.name, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = if (selected) Palette.fg else Palette.muted, modifier = Modifier.weight(1f),
            )
            if (star) {
                Icon(
                    if (favorite) Icons.Default.Star else Icons.Default.StarBorder,
                    tr(if (favorite) "Remove {name} from favorites" else "Add {name} to favorites", "name" to stock.name),
                    tint = if (favorite) Palette.accent else Palette.faint,
                    modifier = Modifier.clip(CircleShape).clickable { editor.toggleFavorite(stock) }.padding(8.dp).size(18.dp),
                )
            }
        }
    }

    @OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
    @Composable
    private fun StockTile(editor: Editor, stock: Stock, selected: Boolean, modifier: Modifier, choose: (Stock) -> Unit) {
        val star = !LabScan.isEntry(stock.id)
        val thumbnail = editor.thumbnails[stock.id]
        val longSide = with(LocalDensity.current) { 140.dp.roundToPx() }
        // Asked for as the tile shows, and again once the edit it shows is stale.
        val wanted = editor.tileKey(stock)
        LaunchedEffect(wanted) { if (wanted != null) editor.wantThumbnail(stock, longSide) }
        val favorite = editor.isFavorite(stock)
        // Tap to choose; long press, or the star, to add to or remove from the favourites.
        Column(modifier.combinedClickable(onClick = { choose(stock) }, onLongClick = if (star) ({ editor.toggleFavorite(stock) }) else null)) {
            Box(
                Modifier.fillMaxWidth().aspectRatio(1.3f).clip(RoundedCornerShape(5.dp)).background(Palette.field)
                    .then(if (selected) Modifier.border(2.dp, Palette.accent, RoundedCornerShape(5.dp)) else Modifier),
            ) {
                if (thumbnail != null) {
                    val rotation = editor.rotation
                    val flip = editor.flip
                    val image = remember(thumbnail.second, rotation, flip) { editor.turned(thumbnail.second).asImageBitmap() }
                    Image(
                        image, stock.name, contentScale = ContentScale.Crop,
                        alpha = if (thumbnail.first == wanted) 1f else .55f,
                        modifier = Modifier.fillMaxWidth().aspectRatio(1.3f),
                    )
                }
                if (star) {
                    Icon(
                        if (favorite) Icons.Default.Star else Icons.Default.StarBorder,
                        tr(if (favorite) "Remove {name} from favorites" else "Add {name} to favorites", "name" to stock.name),
                        tint = if (favorite) Palette.accent else Color.White.copy(alpha = .7f),
                        modifier = Modifier.align(Alignment.TopEnd).clickable { editor.toggleFavorite(stock) }
                            .padding(3.dp).size(18.dp),
                    )
                }
            }
            Text(
                stock.name, fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = if (selected) Palette.fg else Palette.muted, modifier = Modifier.padding(top = 3.dp),
            )
        }
    }
}
