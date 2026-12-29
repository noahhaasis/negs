package dev.negs.app.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.selection.triStateToggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TriStateCheckbox
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.Editor
import dev.negs.app.PresetGroup
import dev.negs.app.PresetRow
import dev.negs.app.PresetSheet
import dev.negs.app.PresetTick
import dev.negs.app.tr

/**
 * New preset: the name, what of the photograph's settings the preset saves,
 * Cancel and Save (design/proposals/r41-preset-chooser-android.html, layout
 * A). Drawn over the editor in the app's own window, so the keyboard's inset
 * moves only it. A drag doesn't dismiss it: Cancel and Back do. In landscape
 * the name and the buttons stand beside the list.
 */
@Composable
fun NewPresetSheet(editor: Editor, state: MutableState<PresetSheet?>) {
    val sheet = state.value ?: return
    val focus = LocalFocusManager.current
    val close = {
        editor.endPresetSave()
        state.value = null
    }
    // Every change takes the engine's complaint about the last Save with it.
    val change = { to: (PresetSheet) -> PresetSheet -> state.value = state.value?.let { to(it).copy(error = null) } }

    val save = editor.presetSave
    val closing by rememberUpdatedState(close)
    LaunchedEffect(save) {
        when (save) {
            Editor.PresetSave.Done -> closing()
            is Editor.PresetSave.Failed -> {
                state.value = state.value?.copy(error = save.reason)
                editor.endPresetSave()
            }
            else -> {}
        }
    }

    // With the keyboard up, Back closes it before it gets here.
    BackHandler { close() }

    val problem = editor.presetNameProblem(sheet.name.trim())
    val complaint = problem ?: sheet.error ?: if (sheet.canSave) "" else tr("Tick at least one.")
    val canSave = problem == null && sheet.canSave

    BoxWithConstraints(
        Modifier.fillMaxSize().background(Color(0x70000000)).pointerInput(Unit) { detectTapGestures { } },
    ) {
        // From the window, not from what the keyboard leaves of it.
        val land = maxWidth > maxHeight && maxWidth >= 560.dp
        val typing = WindowInsets.ime.getBottom(LocalDensity.current) > 0
        Column(
            Modifier.fillMaxSize()
                .windowInsetsPadding(WindowInsets.statusBars.union(WindowInsets.displayCutout).only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal)),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Column(
                Modifier.widthIn(max = 640.dp).fillMaxSize()
                    .clip(RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp))
                    .background(Palette.panel)
                    .semantics { paneTitle = tr("New preset") }
                    .windowInsetsPadding(WindowInsets.ime.union(WindowInsets.navigationBars).only(WindowInsetsSides.Bottom)),
            ) {
                val name = @Composable { inset: Dp -> NameField(sheet, problem != null, inset) { name -> change { it.rename(name) } } }
                val title = @Composable { inset: Dp ->
                    Text(
                        tr("New preset"), style = NegsType.sectionTitle.copy(fontSize = 21.sp, lineHeight = 26.sp),
                        color = Palette.fg,
                        modifier = Modifier.padding(start = inset, end = inset, bottom = if (land) 6.dp else 10.dp).semantics { heading() },
                    )
                }
                val buttons = @Composable { inset: Dp, bottom: Dp ->
                    Row(Modifier.padding(start = inset, end = inset, bottom = bottom), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        OutlinedButton(
                            onClick = close, shape = RoundedCornerShape(10.dp), border = BorderStroke(1.dp, Palette.line),
                            contentPadding = PaddingValues(horizontal = 8.dp), modifier = Modifier.weight(1f).height(48.dp),
                        ) { Text(tr("Cancel"), color = Palette.fg, fontSize = 15.sp, fontWeight = FontWeight.Bold) }
                        Button(
                            onClick = { focus.clearFocus(); state.value?.let(editor::savePreset) }, enabled = canSave,
                            shape = RoundedCornerShape(10.dp), contentPadding = PaddingValues(horizontal = 8.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = Palette.accent, contentColor = Palette.bg,
                                disabledContainerColor = Palette.fg.copy(alpha = .12f), disabledContentColor = Palette.fg.copy(alpha = .38f),
                            ),
                            modifier = Modifier.weight(1f).height(48.dp),
                        ) { Text(tr("Save"), fontSize = 15.sp, fontWeight = FontWeight.Bold) }
                    }
                }
                val groups = @Composable { modifier: Modifier ->
                    Column(modifier) {
                        Row(Modifier.fillMaxWidth().height(48.dp).padding(start = 18.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                            // With the keyboard up in landscape there's no room under the name.
                            if (land && typing && complaint.isNotEmpty()) {
                                Box(Modifier.weight(1f)) { ComplaintText(complaint) }
                            } else {
                                Text(tr("Save"), fontSize = 13.sp, fontWeight = FontWeight.Medium, color = Palette.muted, modifier = Modifier.weight(1f))
                            }
                            TextButton(onClick = { change { it.setAll(true) } }) { Text(tr("All"), color = Palette.accent) }
                            TextButton(onClick = { change { it.setAll(false) } }) { Text(tr("None"), color = Palette.accent) }
                        }
                        HorizontalDivider(color = Palette.line)
                        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
                            sheet.groups.forEach { Group(it, change) }
                        }
                    }
                }
                Handle(height = if (!land) 36.dp else if (typing) 8.dp else 20.dp, pill = !land || !typing)
                if (!land) {
                    // The footer and buttons are measured first: what's above gets the rest.
                    Column(Modifier.weight(1f).clipToBounds()) {
                        title(18.dp)
                        name(18.dp)
                        Complaint(complaint, 34.dp)
                        groups(Modifier.weight(1f))
                    }
                    HorizontalDivider(color = Palette.line)
                    Footer(PaddingValues(horizontal = 18.dp, vertical = 8.dp))
                    buttons(18.dp, 8.dp)
                } else {
                    Row(Modifier.weight(1f)) {
                        Column(Modifier.width(256.dp).fillMaxHeight()) {
                            Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(top = if (typing) 4.dp else 0.dp)) {
                                if (!typing) title(14.dp)
                                name(14.dp)
                                if (!typing) Complaint(complaint, 30.dp)
                            }
                            if (!typing) Footer(PaddingValues(start = 14.dp, end = 14.dp, top = 4.dp, bottom = 8.dp))
                            buttons(14.dp, if (typing) 6.dp else 8.dp)
                        }
                        VerticalDivider(color = Palette.line)
                        groups(Modifier.weight(1f).fillMaxHeight())
                    }
                }
            }
        }
    }
}

/** The sheet's grabber, for the look of a sheet: it doesn't drag. */
@Composable
private fun Handle(height: Dp, pill: Boolean) {
    Box(Modifier.fillMaxWidth().height(height), contentAlignment = Alignment.Center) {
        if (pill) Box(Modifier.size(32.dp, 4.dp).clip(RoundedCornerShape(2.dp)).background(Palette.muted.copy(alpha = .4f)))
    }
}

/** The keys that move a text cursor. */
private val CURSOR_KEYS = setOf(Key.DirectionLeft, Key.DirectionRight, Key.DirectionUp, Key.DirectionDown, Key.MoveHome, Key.MoveEnd)

/**
 * The name. The tap that focuses it selects all of it, and Done only closes the
 * keyboard. All of it is selected from the start and again whenever focus
 * leaves, not only on focus: a key typed before the next frame goes to the
 * selection the field last drew.
 */
@Composable
private fun NameField(sheet: PresetSheet, bad: Boolean, inset: Dp, rename: (String) -> Unit) {
    val focus = LocalFocusManager.current
    fun allOf(text: String) = TextFieldValue(text, TextRange(0, text.length))
    var field by remember { mutableStateOf(allOf(sheet.name)) }
    var focused by remember { mutableStateOf(false) }
    // Set on gaining focus, until the name is typed into or touched again. The
    // focusing tap places its cursor after the focus, and the keyboard may
    // answer with one of its own: either would undo the selection.
    var keepSelected by remember { mutableStateOf(false) }
    val selection = LocalTextSelectionColors.current
    OutlinedTextField(
        field,
        onValueChange = {
            val typed = it.text != field.text
            if (typed) keepSelected = false
            val whole = it.selection.collapsed || it.selection.max - it.selection.min == it.text.length
            field = if (keepSelected && whole) allOf(field.text) else it
            if (typed) rename(it.text)
        },
        singleLine = true,
        isError = bad,
        // The selection shows only once the field has focus.
        colors = OutlinedTextFieldDefaults.colors(
            selectionColors = if (focused) selection else TextSelectionColors(selection.handleColor, Color.Transparent),
        ),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { focus.clearFocus() }),
        modifier = Modifier.fillMaxWidth().padding(horizontal = inset)
            .onFocusChanged {
                if (it.isFocused != focused) {
                    focused = it.isFocused
                    keepSelected = focused
                    field = allOf(field.text)
                }
            }
            // The next touch places the cursor, and so do the arrow keys.
            .pointerInput(Unit) {
                awaitEachGesture {
                    awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                    keepSelected = false
                }
            }
            .onPreviewKeyEvent {
                if (it.key in CURSOR_KEYS) keepSelected = false
                false
            },
    )
}

/** Why Save won't: two lines, there whether or not there's anything to say. */
@Composable
private fun Complaint(text: String, inset: Dp) {
    val height = with(LocalDensity.current) { 16.sp.toDp() * 2 + 4.dp }.coerceAtLeast(36.dp)
    Box(Modifier.fillMaxWidth().height(height).padding(start = inset, end = inset, top = 4.dp)) {
        ComplaintText(text)
    }
}

@Composable
private fun ComplaintText(text: String) {
    Text(
        text, color = Palette.danger, fontSize = 12.sp, lineHeight = 16.sp, maxLines = 2, overflow = TextOverflow.Ellipsis,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
}

@Composable
private fun Footer(padding: PaddingValues) {
    Text(
        tr("Per-photo: crop, size, retouch"),
        color = Palette.faint, textAlign = TextAlign.Center,
        style = TextStyle(fontSize = 11.sp, lineHeight = 15.sp, lineBreak = LineBreak.Heading),
        modifier = Modifier.fillMaxWidth().padding(padding),
    )
}

/** A group's row, and under it, when open, its changed settings. */
@Composable
private fun Group(group: PresetGroup, change: ((PresetSheet) -> PresetSheet) -> Unit) {
    val section = group.section
    val enabled = group.dimmed == null
    val open = group.open && group.canOpen
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
        Row(
            Modifier.weight(1f).heightIn(min = 56.dp)
                .triStateToggleable(group.tick.toggled(), enabled = enabled, role = Role.Checkbox) { change { it.toggle(section) } }
                .padding(start = 6.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Tick(group.tick.toggled(), enabled)
            val alpha = if (enabled) 1f else .38f
            Column(Modifier.weight(1f)) {
                Text(
                    section.title, fontSize = 15.sp, lineHeight = 20.sp, color = Palette.fg.copy(alpha = alpha),
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
                Text(
                    group.value(), fontSize = 12.sp, lineHeight = 16.sp, color = Palette.faint.copy(alpha = alpha),
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (group.canOpen) {
            val says = if (open) tr("Hide {group} settings", "group" to section.title) else tr("Show {group} settings", "group" to section.title)
            Box(
                Modifier.width(56.dp).heightIn(min = 56.dp)
                    .clickable(role = Role.Button) { change { it.setOpen(section, !open) } }
                    .semantics { contentDescription = says },
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Default.ExpandMore, null, tint = Palette.muted, modifier = Modifier.rotate(if (open) 180f else 0f))
            }
        } else {
            Spacer(Modifier.width(56.dp))
        }
        Spacer(Modifier.width(4.dp))
    }
    if (!open) return
    Column(Modifier.fillMaxWidth().background(Color(0xFF191919))) {
        group.rows.forEachIndexed { i, row ->
            SubRow(row) { change { it.toggleRow(section, i) } }
        }
        if (section.hasRest) {
            SubRow(PresetRow(tr("Everything else, at its default"), "", "", group.rest), rest = true) { change { it.toggleRest(section) } }
        }
    }
}

@Composable
private fun SubRow(row: PresetRow, rest: Boolean = false, toggle: () -> Unit) {
    BoxWithConstraints {
        // The value keeps its room: a long title gives way first.
        val most = maxWidth * .45f
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp)
                .toggleable(row.ticked, role = Role.Checkbox) { toggle() }
                .padding(start = 30.dp, end = 18.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Tick(ToggleableState(row.ticked), true)
            Text(
                row.title, fontSize = 14.sp, lineHeight = 18.sp,
                color = if (rest) Palette.muted else Palette.fg, fontStyle = if (rest) FontStyle.Italic else FontStyle.Normal,
                maxLines = if (rest) 2 else 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
            )
            if (row.value.isNotEmpty()) {
                Text(
                    row.value, fontSize = 12.sp, color = Palette.faint, textAlign = TextAlign.End,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(start = 12.dp).widthIn(max = most),
                )
            }
        }
    }
}

/** A checkbox in a 48 dp box; the row around it takes the taps. */
@Composable
private fun Tick(state: ToggleableState, enabled: Boolean) {
    Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
        TriStateCheckbox(
            state, onClick = null, enabled = enabled,
            colors = CheckboxDefaults.colors(
                checkedColor = Palette.accent, uncheckedColor = Palette.muted, checkmarkColor = Palette.bg,
                disabledUncheckedColor = Palette.fg.copy(alpha = .38f),
            ),
        )
    }
}

private fun PresetTick.toggled() = when (this) {
    PresetTick.Off -> ToggleableState.Off
    PresetTick.On -> ToggleableState.On
    PresetTick.Mixed -> ToggleableState.Indeterminate
}
