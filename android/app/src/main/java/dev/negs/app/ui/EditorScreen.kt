package dev.negs.app.ui

import android.Manifest
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.net.Uri
import androidx.core.content.ContextCompat
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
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
import androidx.compose.material.icons.filled.Compare
import androidx.compose.material.icons.filled.Crop
import androidx.compose.material.icons.filled.FileOpen
import androidx.compose.material.icons.filled.Flip
import androidx.compose.material.icons.filled.IosShare
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PhotoCamera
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
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.negs.app.Editor
import dev.negs.app.PresetSheet
import dev.negs.app.number
import dev.negs.app.tr

/**
 * The editor: on a phone held upright the photograph above and the
 * inspector's sheet below; held sideways, or on a tablet, the inspector in a
 * column beside it, as in the web app.
 */
@Composable
fun EditorScreen(editor: Editor) {
    var returnToCameraOnBack by rememberSaveable { mutableStateOf(false) }
    val pickPhoto = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        uri?.let {
            returnToCameraOnBack = false
            editor.open(it)
        }
    }
    val browseFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri?.let {
            returnToCameraOnBack = false
            editor.open(it)
        }
    }
    val openPhoto = {
        pickPhoto.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
    }
    val browse = {
        browseFiles.launch(arrayOf("image/*", "application/octet-stream"))
    }
    val saveLut = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
        uri?.let(editor::exportLut)
    }
    val exportLut = { saveLut.launch(editor.lutName()) }

    val context = LocalContext.current
    var showCamera by rememberSaveable { mutableStateOf(false) }
    val requestCameraPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) {
            showCamera = true
        } else {
            editor.notify(tr("Camera permission is needed to take photos."))
        }
    }
    val openCamera = {
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            showCamera = true
        } else {
            requestCameraPermission.launch(Manifest.permission.CAMERA)
        }
    }

    // Kept here, not in the sheet or column, so turning the phone keeps them.
    val snap = rememberSaveable { mutableStateOf(Snap.Mid) }
    val tab = rememberSaveable { mutableStateOf("Stock") }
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
        if (showCamera) {
            CameraScreen(
                editor = editor,
                onClose = {
                    showCamera = false
                    returnToCameraOnBack = false
                },
                onCaptured = { shot ->
                    showCamera = false
                    returnToCameraOnBack = true
                    editor.openCapturedFile(shot.file, shot.name)
                },
            )
            return@CompositionLocalProvider
        }
        BackHandler(enabled = !showCamera && editor.cropSession == null && (snap.value == Snap.High || returnToCameraOnBack)) {
            if (snap.value == Snap.High) {
                snap.value = Snap.Mid
            } else if (returnToCameraOnBack) {
                returnToCameraOnBack = false
                showCamera = true
            }
        }
        // Behind the sheet, the editor isn't there for TalkBack.
        val hidden = if (presetSheet.value != null) Modifier.clearAndSetSemantics { } else Modifier
        BoxWithConstraints(Modifier.fillMaxSize().background(Palette.bg).then(hidden)) {
            // The web app's query: the sheet only where a column beside the
            // photograph doesn't fit (web/app.js SHEET).
            val sheet = (maxWidth < 900.dp && maxHeight > maxWidth) || maxWidth < 640.dp
            if (!sheet) {
                val column = 360.dp
                Row(Modifier.fillMaxSize()) {
                    Stage(editor, openPhoto, openCamera, browse, exportLut, Modifier.weight(1f).fillMaxHeight())
                    Surface(color = Palette.panel, modifier = Modifier.width(column).fillMaxHeight()) {
                        Column(Modifier.statusBarsPadding().navigationBarsPadding()) {
                            InspectorBody(editor, tab, onTab = { tab.value = it }, newPreset)
                        }
                    }
                }
            } else {
                Column(Modifier.fillMaxSize()) {
                    Stage(editor, openPhoto, openCamera, browse, exportLut, Modifier.weight(1f).fillMaxWidth())
                    Sheet(editor, snap, tab, newPreset)
                }
            }
        }
        NewPresetSheet(editor, presetSheet)
    }
}

/** The photograph and what floats over it. */
@Composable
private fun Stage(
    editor: Editor,
    open: () -> Unit,
    openCamera: () -> Unit,
    browse: () -> Unit,
    exportLut: () -> Unit,
    modifier: Modifier,
) {
    val context = LocalContext.current
    BoxWithConstraints(modifier) {
        PhotoView(editor, Modifier.fillMaxSize())
        if (editor.photo == null) EmptyState(editor, open, openCamera, browse, Modifier.align(Alignment.Center))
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
            StraightenDial(session, Modifier.align(Alignment.BottomCenter).padding(bottom = 12.dp))
            CropBar(editor, Modifier.align(Alignment.TopCenter).statusBarsPadding())
        } else {
            TopBar(editor, open, openCamera, browse, exportLut, Modifier.align(Alignment.TopCenter).statusBarsPadding())
        }
        if (editor.showHistogram && editor.histogram != null && session == null && editor.photo != null && editor.message == null) {
            HistogramOverlay(
                editor.histogram!!,
                Modifier.align(Alignment.TopEnd).statusBarsPadding().padding(top = 56.dp, end = 12.dp),
            )
        }
        editor.message?.let { message ->
            MessageCard(
                message = message,
                exporting = editor.exporting,
                onDismiss = editor::dismissMessage,
                onCancelExport = editor::cancelExport,
                onShare = { uri, mime ->
                    context.startActivity(editor.shareIntent(uri, mime))
                },
                modifier = Modifier.align(Alignment.TopCenter).statusBarsPadding().padding(top = 56.dp),
            )
        }
        if (editor.status.isNotEmpty() && editor.cropSession == null) {
            Text(
                editor.status, color = Palette.faint, fontSize = 11.sp, fontFamily = FontFamily.Monospace,
                modifier = Modifier.align(Alignment.BottomStart).padding(horizontal = 12.dp, vertical = 6.dp),
            )
        }
    }
}

@Composable
private fun TopBar(
    editor: Editor,
    open: () -> Unit,
    openCamera: () -> Unit,
    browse: () -> Unit,
    exportLut: () -> Unit,
    modifier: Modifier,
) {
    var menu by remember { mutableStateOf(false) }
    var settings by remember { mutableStateOf(false) }
    var about by remember { mutableStateOf(false) }
    var exportSheet by remember { mutableStateOf(false) }

    Row(modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        ToolButton(onClick = open) { Icon(Icons.Default.FileOpen, tr("Open photo"), modifier = Modifier.size(20.dp)) }
        ToolButton(onClick = openCamera) { Icon(Icons.Default.PhotoCamera, tr("Take photo"), modifier = Modifier.size(20.dp)) }
        if (editor.photo != null) {
            ToolButton(onClick = editor::undo, enabled = editor.canUndo) {
                Icon(
                    Icons.AutoMirrored.Filled.Undo, tr("Undo"),
                    tint = if (editor.canUndo) Palette.fg else Palette.faint.copy(alpha = 0.4f),
                    modifier = Modifier.size(20.dp),
                )
            }
            ToolButton(onClick = editor::redo, enabled = editor.canRedo) {
                Icon(
                    Icons.AutoMirrored.Filled.Redo, tr("Redo"),
                    tint = if (editor.canRedo) Palette.fg else Palette.faint.copy(alpha = 0.4f),
                    modifier = Modifier.size(20.dp),
                )
            }
            ToolButton(onClick = editor::beginCrop) {
                Icon(Icons.Default.Crop, tr("Crop and straighten"), modifier = Modifier.size(20.dp))
            }
            ToolButton(onClick = editor::toggleOriginal, active = editor.showingOriginal) {
                Icon(
                    Icons.Default.Compare, tr("Show Original"),
                    tint = if (editor.showingOriginal) Palette.accent else Palette.muted,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
        Spacer(Modifier.weight(1f))
        // The wordmark while there's room: before a photograph's tools.
        if (editor.photo == null) {
            Text(
                "Negs", color = Color(0xFFFFF6EA), fontSize = 26.sp, fontStyle = FontStyle.Italic, fontFamily = FontFamily.Serif,
                modifier = Modifier.padding(horizontal = 8.dp),
            )
            Spacer(Modifier.weight(1f))
        }
        if (editor.photo != null) {
            Button(
                onClick = { exportSheet = true }, enabled = !editor.exporting && editor.frame != null,
                colors = ButtonDefaults.buttonColors(containerColor = Palette.accent, contentColor = Palette.bg),
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
                modifier = Modifier.height(36.dp),
            ) {
                if (editor.exporting) CircularProgressIndicator(Modifier.size(16.dp), color = Palette.bg, strokeWidth = 2.dp)
                else Icon(Icons.Default.IosShare, null, Modifier.size(17.dp))
                Spacer(Modifier.width(5.dp))
                Text(tr("Export"), fontSize = 13.sp)
            }
        }
        Box {
            ToolButton(onClick = { menu = true }) { Icon(Icons.Default.MoreVert, tr("More"), modifier = Modifier.size(20.dp)) }
            DropdownMenu(menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(
                    text = { Text(tr("Browse files / RAW…")) },
                    onClick = { menu = false; browse() },
                )
                DropdownMenuItem(
                    text = { Text(tr(if (editor.showHistogram) "Hide histogram" else "Show histogram")) },
                    onClick = { editor.chooseShowHistogram(!editor.showHistogram); menu = false },
                )
                DropdownMenuItem(
                    text = { Text(tr(if (editor.advanced) "Hide advanced controls" else "Show advanced controls")) },
                    onClick = { editor.chooseAdvanced(!editor.advanced); menu = false },
                )
                DropdownMenuItem(text = { Text(tr("Reset adjustments")) }, onClick = { editor.resetAdjustments(); menu = false })
                DropdownMenuItem(
                    text = { Text(tr("Export LUT…")) }, enabled = editor.catalog != null,
                    onClick = { menu = false; exportLut() },
                )
                DropdownMenuItem(text = { Text(tr("Settings…")) }, onClick = { menu = false; settings = true })
                DropdownMenuItem(text = { Text(tr("About Negs…")) }, onClick = { menu = false; about = true })
            }
        }
        if (settings) SettingsDialog(editor) { settings = false }
        if (about) AboutDialog { about = false }
        if (exportSheet) ExportSheet(editor) { exportSheet = false }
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
    enabled: Boolean = true,
    active: Boolean = false,
    content: @Composable () -> Unit,
) {
    IconButton(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier
            .padding(horizontal = 2.dp, vertical = 4.dp)
            .size(36.dp)
            .clip(CircleShape)
            .background(if (active) Palette.accent.copy(alpha = 0.25f) else Palette.panel.copy(alpha = 0.85f)),
    ) { content() }
}

@Composable
private fun EmptyState(editor: Editor, open: () -> Unit, openCamera: () -> Unit, browse: () -> Unit, modifier: Modifier) {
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
                Text(tr("Develop a photo on film"), fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
                Text(
                    tr("Open a RAW, JPEG, PNG or TIFF. It stays on your phone."),
                    color = Palette.muted, fontSize = 13.sp, modifier = Modifier.padding(top = 4.dp, bottom = 16.dp),
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = openCamera, colors = ButtonDefaults.buttonColors(containerColor = Palette.accent, contentColor = Palette.bg)) {
                        Text(tr("Take photo"))
                    }
                    OutlinedButton(onClick = open) { Text(tr("Open photo")) }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 6.dp)) {
                    TextButton(onClick = { editor.openSample() }) {
                        Text(tr("Try a sample photo"), color = Palette.muted, fontSize = 13.sp)
                    }
                    TextButton(onClick = browse) {
                        Text(tr("Browse files / RAW…"), color = Palette.muted, fontSize = 13.sp)
                    }
                }
            }
        }
    }
}

@Composable
private fun MessageCard(
    message: Editor.Message,
    exporting: Boolean,
    onDismiss: () -> Unit,
    onCancelExport: () -> Unit,
    onShare: (Uri, String) -> Unit,
    modifier: Modifier,
) {
    LaunchedEffect(message, exporting) {
        if (!exporting && !message.error && message.share == null && !message.text.endsWith("…")) {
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
private fun PhotoView(editor: Editor, modifier: Modifier) {
    val frame = editor.frame
    val shownBitmap: Bitmap? = if (editor.showingOriginal) editor.original ?: frame?.bitmap else frame?.bitmap
    val session = editor.cropSession
    if (session != null && frame != null) {
        val top = with(LocalDensity.current) { androidx.compose.foundation.layout.WindowInsets.Companion.statusBars.getTop(this).toFloat() }
        CropOverlay(editor, session, frame.bitmap, top, modifier)
        return
    }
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
            .pointerInput(Unit) {
                detectTransformGestures { _, pan, zoom, _ ->
                    scale = (scale * zoom).coerceIn(1f, 8f)
                    offset = if (scale == 1f) Offset.Zero else offset + pan
                }
            }
            .pointerInput(Unit) {
                detectTapGestures(onDoubleTap = { at ->
                    if (scale > 1f) { scale = 1f; offset = Offset.Zero } else {
                        scale = 3f
                        offset = (Offset(size.width / 2f, size.height / 2f) - at) * 2f
                    }
                })
            },
    ) {
        // Measure the padded photo area even before the first frame arrives so
        // the first settled render already targets the exact fitted viewport.
        Box(
            Modifier.fillMaxSize().statusBarsPadding().padding(start = 12.dp, end = 12.dp, top = 56.dp, bottom = 12.dp)
                .onSizeChanged { canvasSize = it },
        ) {
            if (shownBitmap != null && out != null) {
                Canvas(
                    Modifier.fillMaxSize()
                        .graphicsLayer(scaleX = scale, scaleY = scale, translationX = offset.x, translationY = offset.y),
                ) {
                    val vignette = if (editor.showingOriginal) null else floatArrayOf(
                        (editor.get("vignette.amount").number() ?: 0.0).toFloat(),
                        (editor.get("vignette.midpoint").number() ?: 50.0).toFloat(),
                        (editor.get("vignette.roundness").number() ?: 0.0).toFloat(),
                        (editor.get("vignette.feather").number() ?: 50.0).toFloat(),
                    )
                    drawPresented(shownBitmap, editor.crop, editor.rotation, out, border, texture, vignette, flip = editor.flip)
                }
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
        val tabsOnly = 92.dp
        val target = when (snap) {
            Snap.Low -> tabsOnly
            Snap.Mid -> screen * 0.45f
            Snap.High -> screen * 0.8f
        }
        val height by animateDpAsState(
            (target + with(density) { (-dragged).toDp() }).coerceIn(tabsOnly, screen * 0.9f), label = "sheet",
        )
        Surface(color = Palette.panel, modifier = Modifier.fillMaxWidth().height(height)) {
            Column(Modifier.navigationBarsPadding()) {
                Box(
                    Modifier.fillMaxWidth().height(22.dp)
                        .pointerInput(Unit) {
                            detectTapGestures { snap = Snap.entries[(snap.ordinal + 1) % Snap.entries.size] }
                        }
                        .pointerInput(Unit) {
                            detectVerticalDragGestures(
                                onDragEnd = {
                                    val now = with(density) { (target.toPx() - dragged) }
                                    val heights = Snap.entries.associateWith { s ->
                                        with(density) {
                                            when (s) { Snap.Low -> tabsOnly; Snap.Mid -> screen * 0.45f; Snap.High -> screen * 0.8f }.toPx()
                                        }
                                    }
                                    snap = heights.minBy { kotlin.math.abs(it.value - now) }.key
                                    dragged = 0f
                                },
                            ) { _, dy -> dragged += dy }
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    Box(Modifier.size(36.dp, 4.dp).clip(RoundedCornerShape(2.dp)).background(Palette.line))
                }
                if (editor.cropSession != null) LaunchedEffect(Unit) { if (snap == Snap.Low) snap = Snap.Mid }
                InspectorBody(editor, tab, onTab = { tab.value = it; if (snap == Snap.Low) snap = Snap.Mid }, newPreset)
            }
        }
    }
}

/** The inspector's tabs and the chosen one's controls, or the crop's while cropping. */
@Composable
private fun ColumnScope.InspectorBody(editor: Editor, tab: MutableState<String>, onTab: (String) -> Unit, newPreset: () -> Unit) {
    val cropping = editor.cropSession
    if (cropping != null) {
        CropInspector(editor, cropping, Modifier.weight(1f))
        return
    }
    val tabs = Inspector.tabs(editor)
    if (tab.value !in tabs) tab.value = "Stock"
    val selected = tabs.indexOf(tab.value).coerceAtLeast(0)
    ScrollableTabRow(
        selectedTabIndex = selected,
        containerColor = Palette.panel, contentColor = Palette.fg, edgePadding = 8.dp,
        divider = { HorizontalDivider(color = Palette.line) },
        // The Scan tab can arrive (a preset sets one of its settings) before
        // the row has measured it: Material's own indicator throws then.
        indicator = { positions ->
            positions.getOrNull(selected)?.let {
                TabRowDefaults.SecondaryIndicator(with(TabRowDefaults) { Modifier.tabIndicatorOffset(it) })
            }
        },
    ) {
        tabs.forEach { t ->
            Tab(
                selected = t == tab.value,
                onClick = { onTab(t) },
                text = { Text(tr(t), color = if (t == tab.value) Palette.fg else Palette.muted) },
            )
        }
    }
    Inspector.Content(editor, tab.value, Modifier.weight(1f), newPreset)
}
