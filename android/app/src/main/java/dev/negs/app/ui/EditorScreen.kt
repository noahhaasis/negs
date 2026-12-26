package dev.negs.app.ui

import android.graphics.Bitmap
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Redo
import androidx.compose.material.icons.automirrored.filled.RotateLeft
import androidx.compose.material.icons.automirrored.filled.RotateRight
import androidx.compose.material.icons.automirrored.filled.Undo
import androidx.compose.material.icons.filled.AutoFixHigh
import androidx.compose.material.icons.filled.Bookmarks
import androidx.compose.material.icons.filled.CameraAlt
import androidx.compose.material.icons.filled.Compare
import androidx.compose.material.icons.filled.Crop
import androidx.compose.material.icons.filled.FileOpen
import androidx.compose.material.icons.filled.Filter
import androidx.compose.material.icons.filled.Flip
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.GridView
import androidx.compose.material.icons.filled.IosShare
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material.icons.filled.Science
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material.icons.filled.AspectRatio
import androidx.compose.material3.AlertDialog
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Size
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.ScrollableTabRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.material3.TabRowDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.BorderLayout
import dev.negs.app.Editor
import dev.negs.app.PresetSheet
import dev.negs.app.PresentedBounds
import dev.negs.app.R
import dev.negs.app.number
import dev.negs.app.tr
import kotlinx.coroutines.withTimeoutOrNull
import java.io.File

/**
 * The editor: on a phone held upright the photograph above and the
 * inspector's sheet below; held sideways, or on a tablet, the inspector in a
 * column beside it, as in the web app.
 */
@Composable
fun EditorScreen(editor: Editor) {
    val pickPhoto = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        uri?.let(editor::open)
    }
    val pickMany = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(100)) { uris ->
        if (uris.isNotEmpty()) {
            editor.importToLibrary(uris)
            editor.showLibrary = true
        }
    }
    val browseFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri?.let(editor::open)
    }
    val importFolderLauncher = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { treeUri ->
        treeUri?.let(editor::importFolderTree)
    }
    val savePreviewDoc = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("image/jpeg")) { uri ->
        uri?.let(editor::savePreview)
    }
    val openPhoto = {
        pickPhoto.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
    }
    val importMany = {
        pickMany.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
    }
    val importFolder = {
        importFolderLauncher.launch(null)
    }
    val browse = {
        browseFiles.launch(arrayOf("image/*", "application/octet-stream"))
    }
    val savePreview = {
        val base = editor.photo?.name?.substringBeforeLast('.') ?: "negs-preview"
        savePreviewDoc.launch("${base}_preview.jpg")
    }
    val saveLut = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
        uri?.let(editor::exportLut)
    }
    val exportLut = { saveLut.launch(editor.lutName()) }
    var showImportFrom by remember { mutableStateOf(false) }

    // Kept here, not in the sheet or column, so turning the phone keeps them.
    val snap = rememberSaveable { mutableStateOf(Snap.Mid) }
    val tab = rememberSaveable { mutableStateOf("Stock") }
    var immersive by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(editor.photo, editor.cropSession) {
        if (editor.photo == null || editor.cropSession != null) immersive = false
    }
    // New preset's choices, kept through a turn and through Android ending the app.
    val presetSheet = rememberSaveable { mutableStateOf<PresetSheet?>(null) }
    val newPreset = { presetSheet.value = editor.openPresetSheet() }
    // A preset arrived from another app: show it among the presets.
    var presetsSeen by rememberSaveable { mutableStateOf(0) }
    LaunchedEffect(editor.presetsShown) {
        if (editor.presetsShown != presetsSeen) {
            presetsSeen = editor.presetsShown
            tab.value = "Presets"
            if (snap.value == Snap.Low) snap.value = Snap.Mid
        }
    }

    androidx.compose.runtime.CompositionLocalProvider(androidx.compose.material3.LocalContentColor provides Palette.fg) {
        if (editor.showCamera) {
            CameraScreen(editor = editor, onClose = { editor.showCamera = false })
        } else if (editor.showLibrary) {
            LibraryScreen(
                editor = editor,
                onImportPhotos = importMany,
                onImportFolder = importFolder,
                onBackToEditor = { editor.showLibrary = false },
            )
        } else {
            // Behind the sheet, the editor isn't there for TalkBack.
            val hidden = if (presetSheet.value != null) Modifier.clearAndSetSemantics { } else Modifier
            BoxWithConstraints(Modifier.fillMaxSize().background(Palette.bg).then(hidden)) {
                // The web app's query: the sheet only where a column beside the
                // photograph doesn't fit (web/app.js SHEET).
                val sheet = (maxWidth < 900.dp && maxHeight > maxWidth) || maxWidth < 640.dp
                if (!sheet) {
                    val column = 360.dp
                    Row(Modifier.fillMaxSize()) {
                        Stage(
                            editor, openPhoto, browse, importFolder, exportLut, savePreview, { showImportFrom = true },
                            tab.value, immersive, { if (editor.photo != null && editor.cropSession == null) immersive = !immersive },
                            Modifier.weight(1f).fillMaxHeight(),
                        )
                        AnimatedVisibility(visible = !immersive) {
                            Surface(
                                color = Palette.panel,
                                border = androidx.compose.foundation.BorderStroke(0.5.dp, Palette.line),
                                modifier = Modifier.width(column).fillMaxHeight(),
                            ) {
                                Column(Modifier.statusBarsPadding().navigationBarsPadding()) {
                                    InspectorBody(editor, tab, onTab = { tab.value = it }, newPreset)
                                }
                            }
                        }
                    }
                } else {
                    Column(Modifier.fillMaxSize()) {
                        Stage(
                            editor, openPhoto, browse, importFolder, exportLut, savePreview, { showImportFrom = true },
                            tab.value, immersive, { if (editor.photo != null && editor.cropSession == null) immersive = !immersive },
                            Modifier.weight(1f).fillMaxWidth(),
                        )
                        AnimatedVisibility(
                            visible = !immersive,
                            enter = fadeIn(tween(180)) + slideInVertically(tween(220)) { it / 2 },
                            exit = fadeOut(tween(140)),
                        ) {
                            Column {
                                if (editor.showFilmStrip && editor.libraryEntries.isNotEmpty() && editor.cropSession == null) {
                                    FilmStrip(editor)
                                }
                                Sheet(editor, snap, tab, newPreset)
                            }
                        }
                    }
                }
            }
            NewPresetSheet(editor, presetSheet)
        }
        if (showImportFrom) {
            ImportFromDialog(
                onPhotoLibrary = { showImportFrom = false; importMany() },
                onFolder = { showImportFrom = false; importFolder() },
                onFiles = { showImportFrom = false; browse() },
                onDismiss = { showImportFrom = false },
            )
        }
    }
}

/** The photograph and what floats over it. */
@Composable
private fun Stage(
    editor: Editor,
    open: () -> Unit,
    browse: () -> Unit,
    importFolder: () -> Unit,
    exportLut: () -> Unit,
    savePreview: () -> Unit,
    openImportFrom: () -> Unit,
    activeTab: String,
    immersive: Boolean,
    onToggleImmersive: () -> Unit,
    modifier: Modifier,
) {
    val context = LocalContext.current
    var holdingOriginal by remember { mutableStateOf(false) }
    BoxWithConstraints(modifier) {
        PhotoView(
            editor = editor,
            activeTab = activeTab,
            immersive = immersive,
            onSingleTapPhoto = onToggleImmersive,
            onHoldOriginal = { hold ->
                holdingOriginal = hold
                editor.holdOriginal(hold)
            },
            modifier = Modifier.fillMaxSize(),
        )
        if (editor.photo == null) EmptyState(editor, open, browse, importFolder, Modifier.align(Alignment.Center))
        if (editor.exporting) {
            val fraction = editor.exportProgress?.fraction
            val barMod = Modifier.fillMaxWidth().height(2.dp).statusBarsPadding().align(Alignment.TopCenter)
            if (fraction != null) {
                LinearProgressIndicator(
                    progress = { fraction.coerceIn(0f, 1f) },
                    modifier = barMod,
                    color = Palette.accent,
                    trackColor = Color.Transparent,
                )
            } else {
                LinearProgressIndicator(
                    modifier = barMod,
                    color = Palette.accent,
                    trackColor = Color.Transparent,
                )
            }
        } else if (editor.busy) {
            LinearProgressIndicator(
                Modifier.fillMaxWidth().height(2.dp).statusBarsPadding().align(Alignment.TopCenter),
                color = Palette.accent, trackColor = Color.Transparent,
            )
        }
        val session = editor.cropSession
        if (session != null) {
            StraightenDial(session, Modifier.align(Alignment.BottomCenter).padding(bottom = Space.md))
            CropBar(editor, Modifier.align(Alignment.TopCenter).statusBarsPadding())
        } else {
            AnimatedVisibility(
                visible = !immersive,
                enter = fadeIn(tween(180)),
                exit = fadeOut(tween(140)),
                modifier = Modifier.align(Alignment.TopCenter).statusBarsPadding(),
            ) {
                TopBar(editor, open, exportLut, savePreview, openImportFrom, Modifier)
            }
        }
        AnimatedVisibility(
            visible = holdingOriginal,
            enter = fadeIn(tween(100)) + scaleIn(initialScale = 0.92f, animationSpec = tween(100)),
            exit = fadeOut(tween(120)),
            modifier = Modifier.align(Alignment.TopCenter).statusBarsPadding().padding(top = 56.dp),
        ) {
            Text(
                tr("Original"),
                color = Palette.fg,
                fontSize = 11.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier
                    .clip(RoundedCornerShape(14.dp))
                    .background(Palette.bg.copy(alpha = 0.78f))
                    .padding(horizontal = Space.md, vertical = Space.xs),
            )
        }
        editor.message?.let { message ->
            MessageCard(
                message = message,
                exporting = editor.exporting,
                importing = editor.importing,
                onDismiss = editor::dismissMessage,
                onCancelExport = editor::cancelExport,
                onCancelImport = editor::cancelImport,
                onShare = { uri, mime ->
                    context.startActivity(editor.shareIntent(uri, mime))
                },
                modifier = Modifier.align(Alignment.TopCenter).statusBarsPadding().padding(top = 56.dp),
            )
        }
        AnimatedVisibility(
            visible = !immersive && !holdingOriginal && editor.photo != null && session == null && editor.message == null,
            enter = fadeIn(tween(180)),
            exit = fadeOut(tween(120)),
            modifier = Modifier.align(Alignment.BottomCenter).fillMaxWidth(),
        ) {
            DarkroomToolStrip(editor = editor, modifier = Modifier.fillMaxWidth())
        }
        if (!immersive && editor.advanced && editor.status.isNotEmpty() && editor.cropSession == null) {
            Text(
                editor.status,
                color = Palette.faint,
                fontSize = 10.sp,
                fontFamily = FontFamily.Monospace,
                style = androidx.compose.material3.LocalTextStyle.current.copy(fontFeatureSettings = "tnum"),
                modifier = Modifier.align(Alignment.BottomStart).padding(start = Space.lg, bottom = 52.dp),
            )
        }
    }
}

@Composable
private fun DarkroomToolStrip(editor: Editor, modifier: Modifier = Modifier) {
    val haptics = LocalHapticFeedback.current
    val undoDesc = editor.undoLabel?.let { tr("Undo {action}", "action" to it) } ?: tr("Undo")
    val redoDesc = editor.redoLabel?.let { tr("Redo {action}", "action" to it) } ?: tr("Redo")
    Row(
        modifier
            .padding(horizontal = Space.md, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            Modifier
                .clip(RoundedCornerShape(14.dp))
                .background(Palette.panel.copy(alpha = 0.88f))
                .border(0.7.dp, Palette.line, RoundedCornerShape(14.dp))
                .padding(horizontal = 4.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            StripIconButton(onClick = { haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove); editor.undo() }, enabled = editor.canUndo) {
                Icon(Icons.AutoMirrored.Filled.Undo, undoDesc, tint = if (editor.canUndo) Palette.fg else Palette.faint.copy(alpha = 0.35f), modifier = Modifier.size(18.dp))
            }
            StripIconButton(onClick = { haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove); editor.redo() }, enabled = editor.canRedo) {
                Icon(Icons.AutoMirrored.Filled.Redo, redoDesc, tint = if (editor.canRedo) Palette.fg else Palette.faint.copy(alpha = 0.35f), modifier = Modifier.size(18.dp))
            }
            Box(Modifier.size(width = 1.dp, height = 18.dp).background(Palette.line))
            StripIconButton(onClick = { haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove); editor.beginCrop() }) {
                Icon(Icons.Default.Crop, tr("Crop and straighten"), tint = Palette.fg, modifier = Modifier.size(17.dp))
            }
            StripIconButton(
                onClick = { haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove); editor.toggleOriginal() },
                active = editor.showingOriginal,
            ) {
                Icon(Icons.Default.Compare, tr("Show Original"), tint = if (editor.showingOriginal) Palette.accent else Palette.fg, modifier = Modifier.size(17.dp))
            }
        }
        Spacer(Modifier.weight(1f))
        if (editor.showHistogram && (editor.histogram != null || editor.waveform != null)) {
            ScopeOverlay(
                mode = editor.scopeMode,
                histogram = editor.histogram,
                waveform = editor.waveform,
                onToggleMode = {
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    editor.cycleScopeMode()
                },
            )
        }
    }
}

@Composable
private fun StripIconButton(
    onClick: () -> Unit,
    enabled: Boolean = true,
    active: Boolean = false,
    content: @Composable () -> Unit,
) {
    IconButton(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier
            .size(38.dp)
            .clip(CircleShape)
            .background(if (active) Palette.accent.copy(alpha = 0.20f) else Color.Transparent),
    ) { content() }
}

@Composable
private fun ImportFromDialog(
    onPhotoLibrary: () -> Unit,
    onFolder: () -> Unit,
    onFiles: () -> Unit,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = Palette.panel,
        title = { Text(tr("Import from"), style = NegsType.sectionTitle.copy(fontSize = 21.sp, lineHeight = 26.sp), color = Palette.fg) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                ImportSourceRow(Icons.Default.PhotoLibrary, tr("Photo library"), tr("Device photos"), onPhotoLibrary)
                ImportSourceRow(Icons.Default.FolderOpen, tr("Folder"), tr("All photos in folder"), onFolder)
                ImportSourceRow(Icons.Default.FileOpen, tr("Files / RAW"), tr("DNG, RAF, ARW, CR3, TIFF"), onFiles)
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text(tr("Cancel"), color = Palette.muted) }
        },
    )
}

@Composable
private fun ImportSourceRow(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    title: String,
    subtitle: String,
    onClick: () -> Unit,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(8.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = 8.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, contentDescription = null, tint = Palette.accent, modifier = Modifier.size(20.dp))
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(title, color = Palette.fg, fontSize = 14.sp, fontWeight = FontWeight.Medium)
            Text(subtitle, color = Palette.faint, fontSize = 11.sp)
        }
    }
}

@Composable
private fun TopBar(
    editor: Editor,
    open: () -> Unit,
    exportLut: () -> Unit,
    savePreview: () -> Unit,
    openImportFrom: () -> Unit,
    modifier: Modifier,
) {
    var menu by remember { mutableStateOf(false) }
    var settings by remember { mutableStateOf(false) }
    var about by remember { mutableStateOf(false) }
    var exportSheet by remember { mutableStateOf(false) }

    val scrim = if (editor.photo != null) {
        Modifier.background(
            Brush.verticalGradient(
                0f to Palette.bg.copy(alpha = 0.72f),
                0.7f to Palette.bg.copy(alpha = 0.28f),
                1f to Color.Transparent,
            ),
        )
    } else {
        Modifier
    }

    Box(modifier.fillMaxWidth().then(scrim).padding(horizontal = 4.dp, vertical = 2.dp)) {
        if (editor.photo == null) {
            ToolButton(
                onClick = { editor.showLibrary = true },
                modifier = Modifier.align(Alignment.CenterStart),
            ) { Icon(Icons.Default.GridView, tr("Library"), tint = Palette.fg, modifier = Modifier.size(20.dp)) }
            Text(
                "Negs",
                style = NegsType.wordmark.copy(
                    color = Color(0xFFFFF6EA),
                    shadow = androidx.compose.ui.graphics.Shadow(
                        color = Palette.halation.copy(alpha = 0.65f),
                        offset = Offset.Zero,
                        blurRadius = 18f,
                    ),
                ),
                modifier = Modifier.align(Alignment.Center),
            )
            Box(Modifier.align(Alignment.CenterEnd)) {
                ToolButton(onClick = { menu = true }) { Icon(Icons.Default.MoreVert, tr("More"), tint = Palette.fg, modifier = Modifier.size(21.dp)) }
                TopOverflowMenu(
                    expanded = menu,
                    editor = editor,
                    onDismiss = { menu = false },
                    onImportFrom = openImportFrom,
                    onSavePreview = savePreview,
                    onExportLut = exportLut,
                    onSettings = { settings = true },
                    onAbout = { about = true },
                )
            }
        } else {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                ToolButton(onClick = { editor.showLibrary = true }) {
                    Icon(Icons.Default.GridView, tr("Library"), tint = Palette.fg, modifier = Modifier.size(19.dp))
                }
                Text(
                    "Negs",
                    style = NegsType.wordmark.copy(
                        fontSize = 23.sp,
                        lineHeight = 25.sp,
                        color = Palette.fg,
                        shadow = androidx.compose.ui.graphics.Shadow(
                            color = Palette.halation.copy(alpha = 0.62f),
                            offset = Offset.Zero,
                            blurRadius = 18f,
                        ),
                    ),
                    modifier = Modifier.padding(start = 2.dp),
                )
                Spacer(Modifier.weight(1f))
                ToolButton(onClick = { editor.showCamera = true }) {
                    Icon(Icons.Default.CameraAlt, tr("Camera"), tint = Palette.fg, modifier = Modifier.size(19.dp))
                }
                Spacer(Modifier.width(2.dp))
                Button(
                    onClick = { exportSheet = true },
                    enabled = !editor.exporting && editor.frame != null,
                    colors = ButtonDefaults.buttonColors(containerColor = Palette.accent.copy(alpha = 0.92f), contentColor = Palette.bg),
                    shape = RoundedCornerShape(16.dp),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 0.dp),
                    modifier = Modifier.height(32.dp),
                ) {
                    if (editor.exporting) CircularProgressIndicator(Modifier.size(13.dp), color = Palette.bg, strokeWidth = 2.dp)
                    else Icon(Icons.Default.IosShare, null, Modifier.size(14.dp))
                    Spacer(Modifier.width(5.dp))
                    Text(tr("Export"), fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
                }
                Box {
                    ToolButton(onClick = { menu = true }) { Icon(Icons.Default.MoreVert, tr("More"), tint = Palette.fg, modifier = Modifier.size(20.dp)) }
                    TopOverflowMenu(
                        expanded = menu,
                        editor = editor,
                        onDismiss = { menu = false },
                        onImportFrom = openImportFrom,
                        onSavePreview = savePreview,
                        onExportLut = exportLut,
                        onSettings = { settings = true },
                        onAbout = { about = true },
                    )
                }
            }
        }
        if (settings) SettingsDialog(editor) { settings = false }
        if (about) AboutDialog { about = false }
        if (exportSheet) ExportSheet(editor) { exportSheet = false }
    }
}

@Composable
private fun TopOverflowMenu(
    expanded: Boolean,
    editor: Editor,
    onDismiss: () -> Unit,
    onImportFrom: () -> Unit,
    onSavePreview: () -> Unit,
    onExportLut: () -> Unit,
    onSettings: () -> Unit,
    onAbout: () -> Unit,
) {
    DropdownMenu(expanded, onDismissRequest = onDismiss, containerColor = Palette.panel) {
        DropdownMenuItem(
            text = { Text(tr("Import from…")) },
            onClick = { onDismiss(); onImportFrom() },
        )
        if (editor.photo != null && !editor.isActivePhotoInLibrary()) {
            DropdownMenuItem(
                text = { Text(tr("Add to library")) },
                onClick = { onDismiss(); editor.addActivePhotoToLibrary() },
            )
        }
        HorizontalDivider(color = Palette.line)
        DropdownMenuItem(
            text = { Text(tr(if (editor.splitCompare) "Exit split compare" else "Split before / after")) },
            enabled = editor.photo != null,
            onClick = { editor.toggleSplitCompare(); onDismiss() },
        )
        DropdownMenuItem(
            text = { Text(tr(if (editor.showHistogram) "Hide histogram" else "Show histogram")) },
            onClick = { editor.chooseShowHistogram(!editor.showHistogram); onDismiss() },
        )
        DropdownMenuItem(
            text = { Text(tr(if (editor.advanced) "Hide advanced controls" else "Show advanced controls")) },
            onClick = { editor.chooseAdvanced(!editor.advanced); onDismiss() },
        )
        DropdownMenuItem(
            text = { Text(tr("Reset adjustments")) },
            enabled = editor.photo != null,
            onClick = { editor.resetAdjustments(); onDismiss() },
        )
        HorizontalDivider(color = Palette.line)
        DropdownMenuItem(
            text = { Text(tr("Save preview…")) },
            enabled = editor.frame != null,
            onClick = { onDismiss(); onSavePreview() },
        )
        DropdownMenuItem(
            text = { Text(tr("Export LUT…")) },
            enabled = editor.catalog != null,
            onClick = { onDismiss(); onExportLut() },
        )
        HorizontalDivider(color = Palette.line)
        DropdownMenuItem(text = { Text(tr("Settings…")) }, onClick = { onDismiss(); onSettings() })
        DropdownMenuItem(text = { Text(tr("About Negs…")) }, onClick = { onDismiss(); onAbout() })
    }
}

/** Crop mode's bar (web #crop-cancel, #crop-done): turn, flip, then apply or cancel. */
@Composable
private fun CropBar(editor: Editor, modifier: Modifier) {
    val flipped = editor.cropSession?.flip == true
    Row(modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        OutlinedButton(onClick = { editor.endCrop(false) }) { Text(tr("Cancel"), color = Palette.fg) }
        Spacer(Modifier.weight(1f))
        ToolButton(onClick = { editor.rotate(-1) }) { Icon(Icons.AutoMirrored.Filled.RotateLeft, tr("Rotate counterclockwise"), modifier = Modifier.size(20.dp)) }
        ToolButton(onClick = { editor.rotate(1) }) { Icon(Icons.AutoMirrored.Filled.RotateRight, tr("Rotate clockwise"), modifier = Modifier.size(20.dp)) }
        ToolButton(onClick = editor::toggleFlip, active = flipped) {
            Icon(
                Icons.Default.Flip, tr("Flip horizontal"),
                tint = if (flipped) Palette.accent else Palette.fg,
                modifier = Modifier.size(20.dp),
            )
        }
        Spacer(Modifier.weight(1f))
        Button(
            onClick = { editor.endCrop(true) },
            colors = ButtonDefaults.buttonColors(containerColor = Palette.accent, contentColor = Palette.bg),
        ) { Text(tr("Done")) }
    }
}

@Composable
private fun ToolButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    active: Boolean = false,
    content: @Composable () -> Unit,
) {
    IconButton(
        onClick = onClick,
        enabled = enabled,
        modifier = modifier
            .size(48.dp)
            .clip(CircleShape)
            .background(if (active) Palette.accent.copy(alpha = 0.22f) else Color.Transparent),
    ) { content() }
}

@Composable
private fun EmptyState(
    editor: Editor,
    open: () -> Unit,
    browse: () -> Unit,
    importFolder: () -> Unit,
    modifier: Modifier,
) {
    val validRecents = remember(editor.recentPhotos, editor.libraryEntries) {
        editor.recentPhotos.mapNotNull { path ->
            val f = File(path)
            if (f.isFile) f else null
        }.take(5)
    }
    Column(modifier.padding(24.dp).width(320.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        val error = editor.startupError
        when {
            error != null -> {
                Text(tr("The engine didn’t start"), color = Palette.danger, fontWeight = FontWeight.SemiBold)
                Text(error, color = Palette.muted, fontSize = 13.sp, modifier = Modifier.padding(top = 6.dp))
            }
            editor.catalog == null -> {
                CircularProgressIndicator(color = Palette.accent)
                Text(editor.status, color = Palette.muted, modifier = Modifier.padding(top = 12.dp))
            }
            else -> {
                Image(
                    painter = painterResource(R.mipmap.ic_launcher),
                    contentDescription = null,
                    modifier = Modifier
                        .padding(bottom = 16.dp)
                        .size(72.dp)
                        .clip(RoundedCornerShape(18.dp)),
                )
                Text(tr("Develop a photo on film"), style = NegsType.sectionTitle.copy(fontSize = 20.sp, lineHeight = 24.sp), color = Palette.fg)
                Text(
                    tr("Open a RAW, JPEG, PNG or TIFF. It stays on your phone."),
                    color = Palette.muted, fontSize = 13.sp, modifier = Modifier.padding(top = 6.dp, bottom = 18.dp),
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (editor.libraryEntries.isNotEmpty()) {
                        Button(
                            onClick = { editor.showLibrary = true },
                            colors = ButtonDefaults.buttonColors(containerColor = Palette.accent, contentColor = Palette.bg),
                        ) {
                            Text(tr("Open library"))
                        }
                        OutlinedButton(onClick = open) { Text(tr("Open photo")) }
                    } else {
                        Button(onClick = open, colors = ButtonDefaults.buttonColors(containerColor = Palette.accent, contentColor = Palette.bg)) {
                            Text(tr("Open photo"))
                        }
                        OutlinedButton(onClick = editor::openSample) { Text(tr("Try a sample photo")) }
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 4.dp)) {
                    TextButton(onClick = importFolder) {
                        Text(tr("Import folder…"), color = Palette.muted, fontSize = 13.sp)
                    }
                    TextButton(onClick = browse) {
                        Text(tr("Browse files / RAW…"), color = Palette.muted, fontSize = 13.sp)
                    }
                }
                if (validRecents.isNotEmpty()) {
                    HorizontalDivider(color = Palette.line, modifier = Modifier.padding(vertical = 10.dp))
                    Text(
                        tr("Recent photos"),
                        color = Palette.faint, fontSize = 11.sp, fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.fillMaxWidth().padding(bottom = 4.dp),
                    )
                    validRecents.forEach { file ->
                        val entry = editor.libraryEntries.firstOrNull { it.file.absolutePath == file.absolutePath }
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .height(48.dp)
                                .clip(RoundedCornerShape(6.dp))
                                .clickable {
                                    if (entry != null) editor.openLibraryPhoto(entry)
                                    else editor.open(Uri.fromFile(file))
                                }
                                .padding(horizontal = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                middleEllipsize(file.name, 34),
                                color = Palette.fg,
                                fontSize = 13.sp,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                }
            }
        }
    }
}

private fun middleEllipsize(text: String, maxChars: Int): String {
    if (text.length <= maxChars || maxChars < 10) return text
    val tail = (maxChars / 2 - 2).coerceAtLeast(4)
    val head = (maxChars - tail - 1).coerceAtLeast(4)
    return text.take(head) + "…" + text.takeLast(tail)
}

@Composable
private fun MessageCard(
    message: Editor.Message,
    exporting: Boolean,
    importing: Boolean,
    onDismiss: () -> Unit,
    onCancelExport: () -> Unit,
    onCancelImport: () -> Unit,
    onShare: (Uri, String) -> Unit,
    modifier: Modifier,
) {
    LaunchedEffect(message, exporting, importing) {
        if (!exporting && !importing && !message.error && message.share == null && !message.text.endsWith("…")) {
            kotlinx.coroutines.delay(4000)
            onDismiss()
        }
    }
    Surface(
        modifier.padding(horizontal = 12.dp),
        shape = RoundedCornerShape(8.dp),
        color = Palette.panel,
        border = androidx.compose.foundation.BorderStroke(1.dp, if (message.error) Palette.danger else Palette.line),
        shadowElevation = 6.dp,
    ) {
        Row(Modifier.padding(start = 12.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                message.text, color = if (message.error) Palette.danger else Palette.fg, fontSize = 13.sp,
                modifier = Modifier.weight(1f, fill = false).padding(vertical = 10.dp),
            )
            if (exporting) {
                TextButton(onClick = onCancelExport) { Text(tr("Cancel"), color = Palette.danger) }
            } else if (importing) {
                TextButton(onClick = onCancelImport) { Text(tr("Cancel"), color = Palette.danger) }
            } else {
                message.share?.let { uri ->
                    TextButton(onClick = { onShare(uri, message.shareMime); onDismiss() }) {
                        Text(tr("Share…"), color = Palette.accent)
                    }
                }
                TextButton(onClick = onDismiss) { Text(tr("OK"), color = Palette.muted) }
            }
        }
    }
}

/**
 * The photograph, fitted, with pinch to zoom and drag to pan; double tap
 * zooms in and back. It shows cropped, turned and in its border, as it will
 * export; while cropping, whole, under the crop's overlay.
 */
@Composable
private fun PhotoView(
    editor: Editor,
    activeTab: String,
    immersive: Boolean,
    onSingleTapPhoto: () -> Unit,
    onHoldOriginal: (Boolean) -> Unit,
    modifier: Modifier,
) {
    val frame = editor.frame
    val shownBitmap: Bitmap? = if (editor.showingOriginal && !editor.splitCompare) editor.original ?: frame?.bitmap else frame?.bitmap
    val session = editor.cropSession
    if (session != null && frame != null) {
        val top = with(LocalDensity.current) { androidx.compose.foundation.layout.WindowInsets.Companion.statusBars.getTop(this).toFloat() }
        CropOverlay(editor, session, frame.bitmap, top, modifier)
        return
    }
    val retouchActive = (activeTab == "Retouch" || editor.negativePickMode != null) && frame != null
    var scale by remember { mutableFloatStateOf(1f) }
    var offset by remember { mutableStateOf(Offset.Zero) }
    var canvasSize by remember { mutableStateOf(IntSize.Zero) }
    LaunchedEffect(editor.photo) { scale = 1f; offset = Offset.Zero }
    LaunchedEffect(canvasSize, scale) {
        if (canvasSize.width > 0 && canvasSize.height > 0) {
            editor.updateViewport(canvasSize.width, canvasSize.height, scale)
        }
    }
    val border = editor.border
    val out = editor.outputSize()
    // The film frame's or strip's texture, loaded once it's wanted.
    val textureKey = out?.let { (w, h) -> editor.textureKey(w, h) }
    LaunchedEffect(textureKey, editor.borderTexture) { textureKey?.let(editor::wantTexture) }
    val texture = editor.borderTexture?.takeIf { it.first == textureKey }?.second
    Box(
        modifier
            .pointerInput(editor.splitCompare, retouchActive) {
                if (retouchActive) return@pointerInput
                if (editor.splitCompare) {
                    detectHorizontalDragGestures { change, _ ->
                        change.consume()
                        editor.splitFraction = (change.position.x / size.width.coerceAtLeast(1)).coerceIn(0.05f, 0.95f)
                    }
                } else {
                    detectTransformGestures { _, pan, zoom, _ ->
                        scale = (scale * zoom).coerceIn(1f, 8f)
                        offset = if (scale == 1f) Offset.Zero else offset + pan
                    }
                }
            }
            .pointerInput(retouchActive, editor.splitCompare) {
                if (retouchActive) return@pointerInput
                detectTapGestures(
                    onTap = { if (!editor.splitCompare) onSingleTapPhoto() },
                    onDoubleTap = { at ->
                        if (scale > 1f) { scale = 1f; offset = Offset.Zero } else {
                            scale = 3f
                            offset = (Offset(size.width / 2f, size.height / 2f) - at) * 2f
                        }
                    },
                    onPress = {
                        if (!editor.splitCompare && editor.photo != null) {
                            var held = false
                            val released = withTimeoutOrNull(260L) { tryAwaitRelease() }
                            if (released == null) {
                                held = true
                                onHoldOriginal(true)
                                try {
                                    tryAwaitRelease()
                                } finally {
                                    onHoldOriginal(false)
                                }
                            }
                            if (held) onHoldOriginal(false)
                        }
                    },
                )
            },
    ) {
        // Measure the padded photo area even before the first frame arrives so
        // the first settled render already targets the exact fitted viewport.
        val topPad by animateDpAsState(
            targetValue = if (immersive) 8.dp else 56.dp,
            animationSpec = spring(dampingRatio = 0.85f, stiffness = Spring.StiffnessMediumLow),
            label = "photoTopPad",
        )
        val bottomPad by animateDpAsState(
            targetValue = if (immersive) 8.dp else 54.dp,
            animationSpec = spring(dampingRatio = 0.85f, stiffness = Spring.StiffnessMediumLow),
            label = "photoBottomPad",
        )
        Box(
            Modifier.fillMaxSize().statusBarsPadding().padding(top = topPad, bottom = bottomPad)
                .onSizeChanged { canvasSize = it },
        ) {
            if (shownBitmap != null && out != null) {
                Canvas(
                    Modifier.fillMaxSize()
                        .graphicsLayer(scaleX = scale, scaleY = scale, translationX = offset.x, translationY = offset.y),
                ) {
                    val vignette = if (editor.showingOriginal && !editor.splitCompare) null else floatArrayOf(
                        (editor.get("vignette.amount").number() ?: 0.0).toFloat(),
                        (editor.get("vignette.midpoint").number() ?: 50.0).toFloat(),
                        (editor.get("vignette.roundness").number() ?: 0.0).toFloat(),
                        (editor.get("vignette.feather").number() ?: 50.0).toFloat(),
                    )
                    if (editor.splitCompare && editor.original != null && frame != null) {
                        val layout = if (border.shown(out.first, out.second)) {
                            BorderLayout.of(border, out.first, out.second, texture?.let { it.width to it.height })
                        } else null
                        val bounds = PresentedBounds.compute(
                            viewW = size.width.toDouble(),
                            viewH = size.height.toDouble(),
                            photoW = out.first.toDouble(),
                            photoH = out.second.toDouble(),
                            borderW = (layout?.width ?: out.first).toDouble(),
                            borderH = (layout?.height ?: out.second).toDouble(),
                            borderX = (layout?.x ?: 0).toDouble(),
                            borderY = (layout?.y ?: 0).toDouble(),
                        )
                        val leftPx = bounds.left.toFloat()
                        val topPx = bounds.top.toFloat()
                        val rightPx = (bounds.left + bounds.width).toFloat()
                        val bottomPx = (bounds.top + bounds.height).toFloat()
                        val splitX = leftPx + (rightPx - leftPx) * editor.splitFraction.coerceIn(0.05f, 0.95f)
                        clipRect(left = 0f, top = 0f, right = splitX, bottom = size.height) {
                            drawPresented(editor.original!!, editor.crop, editor.rotation, out, border, texture, null, flip = editor.flip)
                        }
                        clipRect(left = splitX, top = 0f, right = size.width, bottom = size.height) {
                            drawPresented(frame.bitmap, editor.crop, editor.rotation, out, border, texture, vignette, flip = editor.flip)
                        }
                        drawLine(Palette.fg.copy(alpha = 0.92f), Offset(splitX, topPx), Offset(splitX, bottomPx), strokeWidth = 1.5.dp.toPx())
                        val pillW = 6.dp.toPx()
                        val pillH = 26.dp.toPx()
                        val pillY = (topPx + bottomPx) * 0.5f - pillH * 0.5f
                        drawRoundRect(
                            color = Palette.accent,
                            topLeft = Offset(splitX - pillW * 0.5f, pillY),
                            size = Size(pillW, pillH),
                            cornerRadius = CornerRadius(pillW * 0.5f, pillW * 0.5f),
                        )
                    } else {
                        drawPresented(shownBitmap, editor.crop, editor.rotation, out, border, texture, vignette, flip = editor.flip)
                    }
                }
            }
            if (retouchActive && out != null) {
                val layout = if (border.shown(out.first, out.second)) {
                    BorderLayout.of(border, out.first, out.second, texture?.let { it.width to it.height })
                } else null
                RetouchOverlay(
                    editor = editor,
                    outSize = out,
                    borderW = layout?.width ?: out.first,
                    borderH = layout?.height ?: out.second,
                    borderX = layout?.x ?: 0,
                    borderY = layout?.y ?: 0,
                    zoom = scale,
                    pan = offset,
                    maskBitmap = editor.dbMaskBitmap?.asImageBitmap(),
                    modifier = Modifier.fillMaxSize(),
                )
            }
        }
    }
}

private enum class Snap { Low, Mid, High }

/**
 * The inspector's sheet (web/app.js buildSheet): its tabs, at one of three
 * heights. Drag the grabber between them, or tap it to step.
 */
@Composable
private fun Sheet(editor: Editor, snapState: MutableState<Snap>, tab: MutableState<String>, newPreset: () -> Unit) {
    var snap by snapState
    var dragged by remember { mutableFloatStateOf(0f) }
    BoxWithConstraints {
        val screen = maxHeight
        val density = LocalDensity.current
        val tabsOnly = 108.dp
        val target = when (snap) {
            Snap.Low -> tabsOnly
            Snap.Mid -> screen * 0.46f
            Snap.High -> screen * 0.84f
        }
        val height by animateDpAsState(
            targetValue = (target + with(density) { (-dragged).toDp() }).coerceIn(tabsOnly, screen * 0.9f),
            animationSpec = spring(dampingRatio = 0.84f, stiffness = Spring.StiffnessMediumLow),
            label = "sheet",
        )
        Surface(
            color = Palette.panel,
            shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp),
            border = androidx.compose.foundation.BorderStroke(0.7.dp, Palette.hairline),
            modifier = Modifier.fillMaxWidth().height(height),
        ) {
            Column(Modifier.navigationBarsPadding()) {
                Box(
                    Modifier.fillMaxWidth().height(26.dp)
                        .pointerInput(Unit) {
                            detectTapGestures { snap = Snap.entries[(snap.ordinal + 1) % Snap.entries.size] }
                        }
                        .pointerInput(Unit) {
                            detectVerticalDragGestures(
                                onDragEnd = {
                                    val now = with(density) { (target.toPx() - dragged) }
                                    val heights = Snap.entries.associateWith { s ->
                                        with(density) {
                                            when (s) { Snap.Low -> tabsOnly; Snap.Mid -> screen * 0.46f; Snap.High -> screen * 0.84f }.toPx()
                                        }
                                    }
                                    snap = heights.minBy { kotlin.math.abs(it.value - now) }.key
                                    dragged = 0f
                                },
                            ) { _, dy -> dragged += dy }
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    Box(Modifier.size(34.dp, 3.5.dp).clip(RoundedCornerShape(2.dp)).background(Color.White.copy(alpha = 0.16f)))
                }
                if (editor.cropSession != null) LaunchedEffect(Unit) { if (snap == Snap.Low) snap = Snap.Mid }
                InspectorBody(editor, tab, onTab = { tab.value = it; if (snap == Snap.Low) snap = Snap.Mid }, newPreset)
            }
        }
    }
}

/**
 * The inspector's tabs and the chosen one's controls, or the crop's while cropping.
 * Renders a one-handed 6-icon darkroom dock (`Presets`, `Stock`, `Prep`, `Lab`,
 * `Retouch`, `Output`) so every workflow stays visible on a phone screen with
 * zero clipped text scrolling. `Lab` reveals sub-pills (`Camera`, `Film`, `Print`,
 * and `Scan` when advanced/modified).
 */
@Composable
private fun ColumnScope.InspectorBody(editor: Editor, tab: MutableState<String>, onTab: (String) -> Unit, newPreset: () -> Unit) {
    val cropping = editor.cropSession
    if (cropping != null) {
        CropInspector(editor, cropping, Modifier.weight(1f))
        return
    }
    val allTabs = Inspector.tabs(editor)
    if (tab.value !in allTabs) tab.value = "Stock"
    val labTabs = listOf("Camera", "Film", "Print", "Scan").filter { it in allTabs }
    var lastLabTab by rememberSaveable { mutableStateOf("Film") }
    if (tab.value in labTabs) lastLabTab = tab.value
    val activeDock = if (tab.value in labTabs) "Lab" else tab.value

    if (activeDock == "Lab" && labTabs.size > 1) {
        Box(Modifier.fillMaxWidth().padding(start = Space.lg, end = Space.lg, top = 2.dp, bottom = 8.dp)) {
            SegmentedRail(
                items = labTabs.map { it to tr(it) },
                selectedId = tab.value,
                onSelect = { onTab(it) },
            )
        }
    }

    AnimatedContent(
        targetState = tab.value,
        transitionSpec = {
            (fadeIn(tween(180)) + slideInVertically(tween(180)) { it / 28 }) togetherWith fadeOut(tween(110))
        },
        modifier = Modifier.weight(1f),
        label = "inspectorTab",
    ) { activeTabName ->
        Inspector.Content(editor, activeTabName, Modifier.fillMaxSize(), newPreset)
    }

    HorizontalDivider(color = Palette.hairline)
    val dockItems = listOf(
        Triple("Presets", tr("Presets"), Icons.Default.Bookmarks),
        Triple("Stock", tr("Stock"), Icons.Default.Filter),
        Triple("Prep", tr("Prep"), Icons.Default.Tune),
        Triple("Lab", tr("Lab"), Icons.Default.Science),
        Triple("Retouch", tr("Retouch"), Icons.Default.AutoFixHigh),
        Triple("Output", tr("Output"), Icons.Default.AspectRatio),
    )
    val haptics = LocalHapticFeedback.current
    Row(
        Modifier.fillMaxWidth().background(Palette.panel).padding(start = Space.xs, end = Space.xs, top = 8.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        dockItems.forEach { (id, label, icon) ->
            val selected = activeDock == id
            val tint by animateColorAsState(if (selected) Palette.accent else Palette.muted, tween(160), label = "dockTint")
            val pillBg by animateColorAsState(if (selected) Palette.accent.copy(alpha = 0.14f) else Color.Transparent, tween(160), label = "dockPill")
            Column(
                Modifier
                    .weight(1f)
                    .height(62.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .clickable {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        onTab(if (id == "Lab") lastLabTab.takeIf { it in labTabs } ?: labTabs.firstOrNull() ?: "Film" else id)
                    },
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                Box(
                    Modifier
                        .size(width = 42.dp, height = 28.dp)
                        .clip(RoundedCornerShape(14.dp))
                        .background(pillBg),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(19.dp))
                }
                Spacer(Modifier.height(5.dp))
                Text(
                    label,
                    color = tint,
                    fontSize = 10.sp,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                    maxLines = 1,
                )
            }
        }
    }
}
