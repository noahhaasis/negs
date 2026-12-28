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
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.Search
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
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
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
import dev.negs.app.ImageSizeControl
import dev.negs.app.LENS_CORRECTION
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
import dev.negs.app.number
import dev.negs.app.text
import dev.negs.app.tr
import kotlin.math.abs

/** The sheet's tabs and their contents (web/app.js TABS, buildControls). */
object Inspector {
    private val sections = Controls.PREP + Controls.LAB + Controls.OUTPUT
    private val VIGNETTE_SHAPE_PATHS = setOf("vignette.midpoint", "vignette.roundness", "vignette.feather")

    fun tabs(editor: Editor): List<String> {
        val order = listOf("Prep", "Stock", "Retouch") + (Controls.LAB + Controls.OUTPUT).map { it.tab } + "Presets"
        return order.distinct().filter { tab ->
            // Scan's sections are all advanced: it shows with them, or once changed.
            tab != "Scan" || editor.advanced || sections.filter { it.tab == "Scan" }.any { s -> s.groups.any { g -> g.controls.any { modified(editor, it) } } }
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
        if (tab == "Retouch") {
            RetouchPane(editor, modifier)
            return
        }
        if (tab == "Film") {
            LaunchedEffect(editor.edit) { editor.refreshToneCurve() }
        }
        val open = remember { mutableStateMapOf<String, Boolean>() }
        var helpDialog by remember { mutableStateOf<Pair<String, String>?>(null) }
        val showHelp: (String, String) -> Unit = { title, body -> helpDialog = title to body }

        LazyColumn(modifier.fillMaxWidth(), contentPadding = PaddingValues(bottom = 24.dp)) {
            if (tab == "Stock") stockItems(editor, showHelp)
            else {
                if (tab == "Film") {
                    item(key = "tone-curve") { ToneCurveCard(editor.toneCurve) }
                }
                if (tab == "Prep" && editor.photo != null) {
                    item(key = "negative-scan") {
                        NegativeScanSection(editor, showHelp)
                        HorizontalDivider(color = Palette.line)
                    }
                }
                sections.filter { it.tab == tab && (!it.raw || editor.raw) }.forEach { section -> sectionItems(editor, tab, section, open, showHelp) }
            }
        }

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
        editor: Editor, tab: String, section: Section, open: MutableMap<String, Boolean>, showHelp: (String, String) -> Unit,
    ) {
        val skipped = section.print && editor.get("io.scan_film").bool() == true
        if (section.title != tab) {
            item(key = "h:${section.title}") {
                Text(
                    tr(section.title), style = NegsType.sectionTitle, color = Palette.fg,
                    modifier = Modifier.padding(start = Space.lg, end = Space.lg, top = 18.dp, bottom = 10.dp),
                )
            }
        }
        if (skipped && section.footer != null) {
            item(key = "f:${section.title}") {
                Text(tr(section.footer), color = Palette.muted, fontSize = 12.sp, modifier = Modifier.padding(horizontal = Space.lg, vertical = 4.dp))
            }
        }
        val loose = section.controls.filter { shows(editor, it, basic = !it.advanced) }
        items(loose, key = { "c:${section.title}:${it.label}:${(it as? Slider)?.path ?: ""}" }) { control ->
            Box(Modifier.padding(horizontal = Space.lg, vertical = 6.dp)) { ControlRow(editor, control, enabled = !skipped, showHelp = showHelp) }
        }
        for (group in section.groups) {
            if (!groupShows(editor, group)) continue
            val id = "${section.title}/${group.title}"
            item(key = "g:$id") {
                GroupHeader(editor, group, open[id] ?: group.open, enabled = !skipped, showHelp = showHelp) { open[id] = !(open[id] ?: group.open) }
            }
            if (open[id] ?: group.open) {
                val shown = group.controls.withIndex().filter { (i, c) -> shows(editor, c, basic = i < group.basic) }.map { it.value }
                val active = group.enable == null || editor.get(group.enable).bool() == true
                items(shown, key = { "c:$id:${it.label}:${pathOf(it)}" }) { control ->
                    Box(Modifier.padding(start = 34.dp, end = Space.lg, top = 6.dp, bottom = 6.dp)) {
                        ControlRow(editor, control, enabled = active && !skipped, showHelp = showHelp)
                    }
                }
            }
        }
        item(key = "d:${section.title}") { HorizontalDivider(color = Palette.line.copy(alpha = 0.7f), modifier = Modifier.padding(top = 12.dp)) }
    }

    private fun pathOf(c: Control) = when (c) {
        is Slider -> c.path
        is Toggle -> c.path
        is Choice -> c.path
        is StockLane -> "${c.path}.${c.index}"
        is ColorFilters -> c.path
        is BorderControl -> c.field.name
        is ImageSizeControl -> c.path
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
        is ImageSizeControl -> editor.isModified(c.path)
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
                .padding(start = 5.dp, end = 3.dp, top = 2.dp, bottom = 2.dp),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Outlined.Info,
                contentDescription = tr("About {label}", "label" to title),
                tint = Palette.faint.copy(alpha = 0.82f),
                modifier = Modifier.size(14.dp),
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
            Modifier.fillMaxWidth().clickable(onClick = toggle).padding(horizontal = Space.lg, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(if (expanded) Icons.Default.ExpandLess else Icons.Default.ExpandMore, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
            Text(title, fontWeight = FontWeight.Medium, fontSize = 13.5.sp, color = Palette.fg, modifier = Modifier.padding(start = 6.dp))
            HelpIcon(title, group.helpText(), showHelp)
            Spacer(Modifier.weight(1f))
            val enable = group.enable
            if (enable != null) {
                NegsSwitch(
                    checked = editor.get(enable).bool() == true,
                    enabled = enabled,
                    onCheckedChange = { editor.set(enable, it.json()) },
                )
            } else Spacer(Modifier.height(34.dp))
        }
    }

    @Composable
    private fun ControlRow(editor: Editor, c: Control, enabled: Boolean, showHelp: (String, String) -> Unit) {
        val help = c.helpText(matched = editor.matchActive())
        when (c) {
            is Slider -> {
                val vignetteActive = c.path !in VIGNETTE_SHAPE_PATHS || abs(editor.get("vignette.amount").number() ?: 0.0) > 1e-6
                SliderRow(
                    tr(c.label), editor.get(c.path).number() ?: editor.defaultValue(c.path).number() ?: c.min,
                    c.min, c.max, c.step, enabled && vignetteActive, editor.isModified(c.path),
                    help = help, showHelp = showHelp,
                    onReset = { editor.defaultValue(c.path)?.let { editor.set(c.path, it) } },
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
                    Text(if (editor.balancing) tr("Balancing…") else tr(c.label), color = Palette.fg)
                }
                Spacer(Modifier.width(4.dp))
                HelpIcon(tr(c.label), help, showHelp)
            }
            is ColorFilters -> ColorFilterRow(editor, c.path, enabled)
            is BorderControl -> BorderRow(editor, c, showHelp)
            is ImageSizeControl -> ImageSizeRow(editor, c, enabled, showHelp)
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

    @OptIn(ExperimentalLayoutApi::class)
    @Composable
    private fun ImageSizeRow(
        editor: Editor,
        control: ImageSizeControl,
        enabled: Boolean,
        showHelp: (String, String) -> Unit,
    ) {
        val currentPx = editor.get(control.path).number()?.toInt()?.takeIf { it > 0 }
        val presets = listOf<Pair<Int?, String>>(
            null to tr("Original"),
            2048 to "2048 px",
            3072 to "3072 px",
            4096 to "4096 px",
            6000 to "6000 px",
        )
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(tr(control.label), color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f, fill = false))
                HelpIcon(tr(control.label), control.help, showHelp)
                Spacer(Modifier.weight(1f))
                Text(
                    currentPx?.let { "$it px" } ?: tr("Original"),
                    style = if (currentPx != null) NegsType.numeric else LocalTextStyle.current.copy(fontSize = 12.sp),
                    color = Palette.muted,
                )
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                presets.forEach { (px, label) ->
                    OutlinedChoiceChip(
                        label = label,
                        selected = currentPx == px,
                        enabled = enabled,
                    ) {
                        val value = if (px == null) kotlinx.serialization.json.JsonNull else px.toDouble().json()
                        editor.set(control.path, value)
                    }
                }
            }
        }
    }

    @OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
    @Composable
    private fun SliderRow(
        label: String, value: Double, min: Double, max: Double, step: Double, enabled: Boolean, modified: Boolean,
        help: String? = null, showHelp: ((String, String) -> Unit)? = null,
        onReset: () -> Unit, onChange: (Double, Boolean) -> Unit, onDone: () -> Unit, resettable: Boolean = true,
    ) {
        val haptics = LocalHapticFeedback.current
        Column(Modifier.fillMaxWidth().alpha(if (enabled) 1f else 0.45f)) {
            // A fixed height, and Reset's slot kept while hidden, so the first
            // change doesn't grow the row or slide the value along.
            Row(Modifier.height(28.dp), verticalAlignment = Alignment.CenterVertically) {
                // Double tap the name to reset, as on desktop.
                Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        label, color = if (modified) Palette.fg else Palette.muted, fontSize = 13.sp,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false).combinedClickable(
                            onClick = {},
                            onDoubleClick = {
                                haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                onReset()
                            },
                        ),
                    )
                    if (help != null && showHelp != null) HelpIcon(label, help, showHelp)
                }
                Text(
                    Controls.format(value, step),
                    style = NegsType.numeric,
                    color = if (modified) Palette.fg else Palette.muted,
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
            NegsSlider(
                value = value.toFloat().coerceIn(min.toFloat(), max.toFloat()),
                onValueChange = { onChange(Controls.snap(it.toDouble(), min, max, step), true) },
                onValueChangeFinished = onDone,
                valueRange = min.toFloat()..max.toFloat(),
                enabled = enabled,
                valueLabel = Controls.format(value, step),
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
            NegsSwitch(checked = checked, onCheckedChange = onChange, enabled = enabled)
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
                Row(
                    Modifier
                        .clip(RoundedCornerShape(10.dp))
                        .background(Palette.field)
                        .border(0.8.dp, Palette.hairline, RoundedCornerShape(10.dp))
                        .clickable(enabled = enabled) { open = true }
                        .padding(start = 12.dp, end = 8.dp, top = 7.dp, bottom = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(tr(Controls.optionTitle(value)), color = Palette.fg, fontSize = 12.sp, fontWeight = FontWeight.Medium)
                    Spacer(Modifier.width(4.dp))
                    Icon(Icons.Default.ExpandMore, contentDescription = null, tint = Palette.muted, modifier = Modifier.size(16.dp))
                }
                DropdownMenu(open, onDismissRequest = { open = false }, containerColor = Palette.panel) {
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
                BorderField.Color -> SwatchRow(label, b.color, on, help, showHelp) { v -> editor.updateBorder { it.copy(color = v) } }
                BorderField.LineColor -> SwatchRow(label, b.lineColor, on, help, showHelp) { v -> editor.updateBorder { it.copy(lineColor = v) } }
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
        0xF2EEE6 -> tr("Paper")
        0x808080 -> tr("Grey")
        0x000000 -> tr("Black")
        else -> BorderSettings.hex(rgb)
    }

    @Composable
    private fun SwatchRow(
        label: String, value: Int, enabled: Boolean,
        help: String? = null, showHelp: ((String, String) -> Unit)? = null,
        onChange: (Int) -> Unit,
    ) {
        Row(Modifier.fillMaxWidth().alpha(if (enabled) 1f else 0.45f), verticalAlignment = Alignment.CenterVertically) {
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                Text(label, color = Palette.muted, fontSize = 13.sp, modifier = Modifier.weight(1f, fill = false))
                if (help != null && showHelp != null) HelpIcon(label, help, showHelp)
            }
            BorderSettings.SWATCHES.forEach { rgb ->
                val desc = swatchDescription(rgb)
                Box(
                    Modifier.padding(start = 8.dp).size(28.dp).clip(CircleShape)
                        .background(Color(0xFF000000 or rgb.toLong()))
                        .border(2.dp, if (rgb == value) Palette.accent else Palette.line, CircleShape)
                        .semantics { contentDescription = desc }
                        .clickable(enabled = enabled) { onChange(rgb) },
                )
            }
        }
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
        val scanFilm = editor.get("io.scan_film").bool() == true
        val showScanToggle = editor.advanced || editor.isModified("io.scan_film") || film?.positive == true

        stockGrid(
            title = "Film",
            groups = withFavorites(catalog.filmGroups(editor.edit.film, editor.fotufilmFilms, editor.showNegsBuilt), editor.favoriteFilms),
            editor = editor,
            help = HelpTexts.FILM,
            showHelp = showHelp,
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
                if (showScanToggle) {
                    item(key = "scan-film") {
                        Box(Modifier.padding(horizontal = 14.dp, vertical = 2.dp)) {
                            SwitchRow(
                                label = tr("Scan film directly"),
                                checked = scanFilm,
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

        if (!scanFilm) {
            val paper = editor.currentPaper()
            stockGrid(
                title = "Paper",
                groups = withFavorites(catalog.paperGroups(editor.edit.paper, editor.showNegsBuilt), editor.favoritePapers),
                editor = editor,
                help = HelpTexts.PAPER,
                showHelp = showHelp,
                headerExtras = {
                    val devTimes = paper?.developmentTimes.orEmpty()
                    if (devTimes.size > 1) {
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
        } else {
            item(key = "scanned") {
                Text(
                    tr("Scanned directly: no paper."), color = Palette.faint, fontSize = 12.sp,
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                )
            }
        }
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
                Row(
                    Modifier
                        .clip(RoundedCornerShape(10.dp))
                        .background(Palette.field)
                        .border(0.8.dp, Palette.hairline, RoundedCornerShape(10.dp))
                        .clickable { open = true }
                        .padding(start = 12.dp, end = 8.dp, top = 7.dp, bottom = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(display, color = Palette.fg, fontSize = 12.sp, fontWeight = FontWeight.Medium)
                    Spacer(Modifier.width(4.dp))
                    Icon(Icons.Default.ExpandMore, contentDescription = null, tint = Palette.muted, modifier = Modifier.size(16.dp))
                }
                DropdownMenu(open, onDismissRequest = { open = false }, containerColor = Palette.panel) {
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
        Row(
            Modifier
                .fillMaxWidth()
                .padding(horizontal = Space.lg, vertical = 10.dp)
                .height(40.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(Palette.well)
                .border(0.8.dp, Palette.line, RoundedCornerShape(10.dp))
                .padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Icons.Default.Search, contentDescription = null, tint = Palette.faint, modifier = Modifier.size(16.dp))
            Spacer(Modifier.width(8.dp))
            Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                if (editor.stockQuery.isEmpty()) {
                    Text(tr("Search films and papers"), color = Palette.faint, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                BasicTextField(
                    value = editor.stockQuery,
                    onValueChange = { editor.stockQuery = it },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions.Default,
                    cursorBrush = SolidColor(Palette.accent),
                    textStyle = androidx.compose.ui.text.TextStyle(fontSize = 13.sp, color = Palette.fg),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (editor.stockQuery.isNotEmpty()) {
                Icon(
                    Icons.Default.Close,
                    contentDescription = tr("Clear"),
                    tint = Palette.faint,
                    modifier = Modifier.clip(CircleShape).clickable { editor.stockQuery = "" }.padding(4.dp).size(16.dp),
                )
            }
        }
    }

    private const val COLUMNS = 3
    /** The favourites' group, ahead of the others. */
    private const val FAVORITES = "Favorites"

    private fun LazyListScope.stockGrid(
        title: String, groups: List<Pair<String, List<Stock>>>, editor: Editor,
        help: String?, showHelp: (String, String) -> Unit,
        headerExtras: LazyListScope.() -> Unit = {},
        choose: (Stock) -> Unit,
    ) {
        if (groups.all { it.second.isEmpty() }) return
        item(key = "t:$title") {
            val current = if (title == "Film") editor.edit.film else editor.edit.paper
            val translated = tr(title)
            Row(Modifier.padding(start = Space.lg, end = Space.lg, top = 14.dp, bottom = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(translated, style = NegsType.sectionTitle, color = Palette.fg)
                HelpIcon(translated, help, showHelp)
                Spacer(Modifier.weight(1f))
                Text(editor.catalog?.stock(current)?.name ?: current, color = Palette.accent.copy(alpha = 0.9f), fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        headerExtras()
        for ((group, stocks) in groups) {
            if (stocks.isEmpty()) continue
            item(key = "gt:$title:$group") {
                Row(
                    Modifier.padding(start = Space.lg, top = 14.dp, bottom = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (group == FAVORITES) {
                        Icon(
                            Icons.Default.Star,
                            contentDescription = null,
                            tint = Palette.accent,
                            modifier = Modifier.padding(end = 5.dp).size(11.dp),
                        )
                    }
                    Text(
                        tr(group).uppercase(),
                        style = NegsType.edgePrint,
                        fontSize = 10.sp,
                        color = Palette.muted,
                    )
                }
            }
            if (editor.stockPreviews) {
                items(stocks.chunked(COLUMNS), key = { row -> "r:$title:$group:" + row.joinToString { it.id } }) { row ->
                    Row(Modifier.padding(start = Space.lg, end = Space.lg, top = 2.dp, bottom = 12.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        row.forEach { stock -> StockTile(editor, stock, group == FAVORITES, Modifier.weight(1f), choose) }
                        repeat(COLUMNS - row.size) { Spacer(Modifier.weight(1f)) }
                    }
                }
            } else {
                items(stocks, key = { "s:$title:$group:${it.id}" }) { stock -> StockRow(editor, stock, choose) }
            }
        }
    }

    /** Without previews (Settings › Film and paper previews): the stock by name, as the web's menus list it. */
    @OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
    @Composable
    private fun StockRow(editor: Editor, stock: Stock, choose: (Stock) -> Unit) {
        val selected = stock.id == (if (stock.paper) editor.edit.paper else editor.edit.film)
        val favorite = editor.isFavorite(stock)
        Row(
            Modifier.fillMaxWidth().height(40.dp)
                .combinedClickable(onClick = { choose(stock) }, onLongClick = { editor.toggleFavorite(stock) })
                .background(if (selected) Palette.accent.copy(alpha = .15f) else Color.Transparent)
                .padding(start = 14.dp, end = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                stock.name, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = if (selected) Palette.fg else Palette.muted, modifier = Modifier.weight(1f),
            )
            Icon(
                if (favorite) Icons.Default.Star else Icons.Default.StarBorder,
                tr(if (favorite) "Remove {name} from favorites" else "Add {name} to favorites", "name" to stock.name),
                tint = if (favorite) Palette.accent else Palette.faint,
                modifier = Modifier.clip(CircleShape).clickable { editor.toggleFavorite(stock) }.padding(8.dp).size(18.dp),
            )
        }
    }

    @OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
    @Composable
    private fun StockTile(editor: Editor, stock: Stock, inFavorites: Boolean, modifier: Modifier, choose: (Stock) -> Unit) {
        val selected = stock.id == (if (stock.paper) editor.edit.paper else editor.edit.film)
        val thumbnail = editor.thumbnails[stock.id]
        val longSide = with(LocalDensity.current) { 140.dp.roundToPx() }
        // Asked for as the tile shows, and again once the edit it shows is stale.
        val wanted = editor.tileKey(stock)
        LaunchedEffect(wanted) { if (wanted != null) editor.wantThumbnail(stock, longSide) }
        val favorite = editor.isFavorite(stock)
        val haptics = LocalHapticFeedback.current
        // Tap to choose; long press, or the star, to add to or remove from the favourites.
        Column(
            modifier.combinedClickable(
                onClick = {
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    choose(stock)
                },
                onLongClick = {
                    haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                    editor.toggleFavorite(stock)
                },
            ),
        ) {
            Box(
                Modifier.fillMaxWidth().aspectRatio(1.28f).clip(RoundedCornerShape(8.dp)).background(Palette.field)
                    .border(
                        width = if (selected) 1.5.dp else 0.6.dp,
                        color = if (selected) Palette.accent else Palette.hairline,
                        shape = RoundedCornerShape(8.dp),
                    ),
            ) {
                if (thumbnail != null) {
                    val rotation = editor.rotation
                    val flip = editor.flip
                    val image = remember(thumbnail.second, rotation, flip) { editor.turned(thumbnail.second).asImageBitmap() }
                    Image(
                        image, stock.name, contentScale = ContentScale.Crop,
                        alpha = if (thumbnail.first == wanted) 1f else .55f,
                        modifier = Modifier.fillMaxWidth().aspectRatio(1.28f),
                    )
                }
                if (selected || !inFavorites) {
                    Box(
                        Modifier
                            .align(Alignment.TopEnd)
                            .padding(5.dp)
                            .size(22.dp)
                            .clip(CircleShape)
                            .background(Palette.bg.copy(alpha = 0.45f))
                            .clickable { editor.toggleFavorite(stock) },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            if (favorite) Icons.Default.Star else Icons.Default.StarBorder,
                            tr(if (favorite) "Remove {name} from favorites" else "Add {name} to favorites", "name" to stock.name),
                            tint = if (favorite) Palette.accent else Color.White.copy(alpha = 0.72f),
                            modifier = Modifier.size(13.dp),
                        )
                    }
                }
            }
            Text(
                stock.name, fontSize = 11.sp, fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = if (selected) Palette.fg else Palette.muted, modifier = Modifier.padding(top = 6.dp),
            )
        }
    }
}
