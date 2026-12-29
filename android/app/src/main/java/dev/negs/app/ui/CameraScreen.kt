package dev.negs.app.ui

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.CaptureResult
import android.hardware.camera2.DngCreator
import android.hardware.camera2.TotalCaptureResult
import android.hardware.camera2.params.MeteringRectangle
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.util.Range
import android.util.Size
import android.view.Surface
import android.view.TextureView
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Cameraswitch
import androidx.compose.material.icons.filled.FlashAuto
import androidx.compose.material.icons.filled.FlashOff
import androidx.compose.material.icons.filled.FlashOn
import androidx.compose.material.icons.filled.GridOn
import androidx.compose.material.icons.filled.Timer
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import dev.negs.app.Editor
import dev.negs.app.PresetFile
import dev.negs.app.PresetStatus
import dev.negs.app.tr
import kotlinx.coroutines.delay
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.math.roundToInt

private enum class CaptureFlash(val label: String) { Off("Off"), Auto("Auto"), On("On") }

/**
 * Analog film & preset camera powered directly by Android `Camera2` (`RAW_SENSOR`
 * DNG via `DngCreator` when the lens supports it, else high-quality JPEG).
 * Saves frames straight into `editor.libraryDir` with a pre-configured `.negs`
 * sidecar for the loaded stock or preset.
 */
@Composable
fun CameraScreen(editor: Editor, onClose: () -> Unit) {
    val context = LocalContext.current
    val haptics = LocalHapticFeedback.current
    BackHandler { onClose() }

    var hasPermission by remember {
        mutableStateOf(ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED)
    }
    val permissionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        hasPermission = granted
    }
    LaunchedEffect(Unit) {
        if (!hasPermission) permissionLauncher.launch(Manifest.permission.CAMERA)
    }

    // Camera menu state
    var loadMode by remember { mutableStateOf("stock") } // "stock" | "preset"
    var selectedFilmId by remember { mutableStateOf(editor.edit.film) }
    var selectedPreset by remember { mutableStateOf<PresetFile?>(editor.presets.firstOrNull()) }
    var showMenuDrawer by remember { mutableStateOf(false) }
    var useRaw by remember { mutableStateOf(true) }
    var rawSupported by remember { mutableStateOf(false) }
    var frontLens by remember { mutableStateOf(false) }
    var flash by remember { mutableStateOf(CaptureFlash.Off) }
    var showGrid by remember { mutableStateOf(true) }
    var timerSec by remember { mutableIntStateOf(0) }
    var countdown by remember { mutableIntStateOf(0) }
    var manualExposure by remember { mutableStateOf(false) }
    var evStops by remember { mutableFloatStateOf(0f) }
    var manualIso by remember { mutableIntStateOf(400) }
    var manualShutterDenom by remember { mutableIntStateOf(125) }
    var isoRange by remember { mutableStateOf<Range<Int>?>(null) }
    var manualFocus by remember { mutableStateOf(false) }
    var focusDistance by remember { mutableFloatStateOf(0f) }
    var minFocusDistance by remember { mutableFloatStateOf(0f) }
    var availableResolutions by remember { mutableStateOf<List<Size>>(emptyList()) }
    var selectedResolution by remember { mutableStateOf<Size?>(null) }
    var livePreviewLook by remember { mutableStateOf(true) }
    var focusReticle by remember { mutableStateOf<Offset?>(null) }
    var shutterFlash by remember { mutableStateOf(false) }
    var cameraError by remember { mutableStateOf<String?>(null) }
    var lastThumb by remember { mutableStateOf<android.graphics.Bitmap?>(null) }
    var captureTrigger by remember { mutableLongStateOf(0L) }

    val availableFilms = remember(editor.catalog, editor.favoriteFilms, editor.showNegsBuilt, editor.fotufilmFilms) {
        val cat = editor.catalog ?: return@remember emptyList()
        val all = cat.filmGroups(selectedFilmId, editor.fotufilmFilms, editor.showNegsBuilt).flatMap { it.second }.distinctBy { it.id }
        val favs = editor.favoriteFilms.mapNotNull { id -> all.firstOrNull { it.id == id } }
        (favs + all.filterNot { it.id in editor.favoriteFilms }).take(18)
    }
    val validPresets = remember(editor.presets, editor.presetStatus.size) {
        editor.presets.filter { editor.presetStatus[it] is PresetStatus.Valid }
    }
    LaunchedEffect(validPresets) {
        if (selectedPreset == null || selectedPreset !in validPresets) {
            selectedPreset = validPresets.firstOrNull()
        }
    }

    val lastFile = editor.cameraLastFile
    LaunchedEffect(lastFile) {
        if (lastFile != null && lastFile.extension.lowercase() in setOf("jpg", "jpeg")) {
            runCatching {
                val opts = BitmapFactory.Options().apply { inSampleSize = 8 }
                lastThumb = BitmapFactory.decodeFile(lastFile.absolutePath, opts)
            }
        }
    }

    LaunchedEffect(countdown) {
        if (countdown > 0) {
            delay(1000L)
            countdown -= 1
            if (countdown == 0) captureTrigger += 1L
        }
    }
    LaunchedEffect(shutterFlash) {
        if (shutterFlash) {
            delay(90L)
            shutterFlash = false
        }
    }
    LaunchedEffect(focusReticle) {
        if (focusReticle != null) {
            delay(1200L)
            focusReticle = null
        }
    }

    Box(Modifier.fillMaxSize().background(Palette.well)) {
        if (!hasPermission) {
            Column(
                Modifier.align(Alignment.Center).padding(horizontal = 32.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(tr("Camera"), style = NegsType.sectionTitle.copy(fontSize = 24.sp), color = Palette.fg)
                Text(tr("Allow camera access to shoot straight to your roll."), color = Palette.muted, fontSize = 13.sp)
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedChoiceChip(tr("Back"), selected = false, onClick = onClose)
                    Button(
                        onClick = { permissionLauncher.launch(Manifest.permission.CAMERA) },
                        colors = ButtonDefaults.buttonColors(containerColor = Palette.accent, contentColor = Palette.bg),
                    ) { Text(tr("Allow camera")) }
                }
            }
            return@Box
        }

        Camera2Viewfinder(
            context = context,
            frontLens = frontLens,
            flash = flash,
            wantRaw = useRaw,
            manualExposure = manualExposure,
            evStops = evStops,
            manualIso = manualIso,
            manualShutterDenom = manualShutterDenom,
            manualFocus = manualFocus,
            focusDistance = focusDistance,
            selectedResolution = selectedResolution,
            liveLookKey = if (livePreviewLook) {
                if (loadMode == "preset") selectedPreset?.name ?: "preset" else selectedFilmId
            } else null,
            captureTrigger = captureTrigger,
            libraryDir = editor.libraryDir,
            onCapabilities = { hasRaw, range, minFocus, sizes ->
                rawSupported = hasRaw
                isoRange = range
                minFocusDistance = minFocus
                availableResolutions = sizes
                if (selectedResolution == null || selectedResolution !in sizes) {
                    selectedResolution = sizes.firstOrNull()
                }
                if (!hasRaw) useRaw = false
            },
            onError = { cameraError = it },
            onCaptured = { savedFile ->
                shutterFlash = true
                val presetToApply = if (loadMode == "preset") selectedPreset else null
                val filmToLoad = if (loadMode == "stock") selectedFilmId else null
                editor.recordCameraCapture(savedFile, filmToLoad, null, presetToApply)
            },
            onTapFocus = { pt -> focusReticle = pt },
            modifier = Modifier.fillMaxSize(),
        )

        // Subtle shutter blackout flash
        if (shutterFlash) {
            Box(Modifier.fillMaxSize().background(Palette.bg.copy(alpha = 0.85f)))
        }

        // Rule-of-thirds viewfinder hairlines
        if (showGrid) {
            Canvas(Modifier.fillMaxSize()) {
                val c = Palette.fg.copy(alpha = 0.22f)
                val sw = 0.7.dp.toPx()
                for (f in listOf(1f / 3f, 2f / 3f)) {
                    drawLine(c, Offset(size.width * f, 0f), Offset(size.width * f, size.height), sw)
                    drawLine(c, Offset(0f, size.height * f), Offset(size.width, size.height * f), sw)
                }
            }
        }

        // Tap-to-focus reticle
        focusReticle?.let { pt ->
            val scale by animateFloatAsState(1f, spring(dampingRatio = 0.55f, stiffness = Spring.StiffnessMedium), label = "reticle")
            Box(
                Modifier
                    .offset { IntOffset((pt.x - 28.dp.toPx()).roundToInt(), (pt.y - 28.dp.toPx()).roundToInt()) }
                    .size(56.dp)
                    .scale(scale)
                    .border(1.2.dp, Palette.accent, RoundedCornerShape(4.dp)),
            )
        }

        // Countdown readout
        if (countdown > 0) {
            Text(
                "$countdown",
                fontFamily = NegsFonts.barlowCondensed,
                fontSize = 84.sp,
                color = Palette.fg.copy(alpha = 0.92f),
                modifier = Modifier.align(Alignment.Center),
            )
        }

        // Top camera bar with gradient scrim
        Row(
            Modifier
                .fillMaxWidth()
                .background(Brush.verticalGradient(0f to Palette.well.copy(alpha = 0.82f), 1f to Color.Transparent))
                .statusBarsPadding()
                .padding(horizontal = 8.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onClose) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, tr("Back to editor"), tint = Palette.fg)
            }
            Text(
                "%02d".format(Locale.ROOT, editor.cameraSessionShots),
                style = NegsType.edgePrint.copy(fontSize = 15.sp),
                color = Palette.accent,
            )
            Spacer(Modifier.weight(1f))
            // Format pill (DNG / JPG)
            OutlinedChoiceChip(
                label = if (useRaw && rawSupported) "RAW" else "JPG",
                selected = useRaw && rawSupported,
                enabled = rawSupported,
                onClick = { useRaw = !useRaw },
            )
            Spacer(Modifier.width(4.dp))
            IconButton(onClick = {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                showGrid = !showGrid
            }) {
                Icon(Icons.Default.GridOn, tr("Grid"), tint = if (showGrid) Palette.accent else Palette.muted, modifier = Modifier.size(20.dp))
            }
            IconButton(onClick = {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                timerSec = when (timerSec) { 0 -> 3; 3 -> 10; else -> 0 }
            }) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(Icons.Default.Timer, tr("Timer"), tint = if (timerSec > 0) Palette.accent else Palette.muted, modifier = Modifier.size(20.dp))
                    if (timerSec > 0) {
                        Text("$timerSec", style = NegsType.edgePrint.copy(fontSize = 8.sp), color = Palette.accent, modifier = Modifier.offset(y = 14.dp))
                    }
                }
            }
            IconButton(onClick = {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                flash = when (flash) {
                    CaptureFlash.Off -> CaptureFlash.Auto
                    CaptureFlash.Auto -> CaptureFlash.On
                    CaptureFlash.On -> CaptureFlash.Off
                }
            }) {
                val icon = when (flash) {
                    CaptureFlash.Off -> Icons.Default.FlashOff
                    CaptureFlash.Auto -> Icons.Default.FlashAuto
                    CaptureFlash.On -> Icons.Default.FlashOn
                }
                Icon(icon, tr("Flash"), tint = if (flash == CaptureFlash.Off) Palette.muted else Palette.accent, modifier = Modifier.size(20.dp))
            }
            IconButton(onClick = {
                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                showMenuDrawer = !showMenuDrawer
            }) {
                Icon(Icons.Default.Tune, tr("Camera menu"), tint = if (showMenuDrawer) Palette.accent else Palette.fg, modifier = Modifier.size(20.dp))
            }
        }

        // Bottom camera deck: optional exposure drawer + Stock|Preset rail + shutter release
        Column(
            Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
                .background(Brush.verticalGradient(0f to Color.Transparent, 0.25f to Palette.well.copy(alpha = 0.78f), 1f to Palette.well.copy(alpha = 0.96f)))
                .navigationBarsPadding()
                .padding(top = 18.dp, bottom = 14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            cameraError?.let { err ->
                Text(err, color = Palette.danger, fontSize = 11.sp, modifier = Modifier.padding(horizontal = Space.lg))
            }

            AnimatedVisibility(
                visible = showMenuDrawer,
                enter = fadeIn(tween(150)) + slideInVertically(tween(180)) { it / 2 },
                exit = fadeOut(tween(120)) + slideOutVertically(tween(150)) { it / 2 },
            ) {
                Column(
                    Modifier
                        .fillMaxWidth()
                        .padding(horizontal = Space.lg)
                        .clip(RoundedCornerShape(14.dp))
                        .background(Palette.panel.copy(alpha = 0.94f))
                        .border(0.7.dp, Palette.line, RoundedCornerShape(14.dp))
                        .padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    SegmentedRail(
                        items = listOf("auto" to tr("Auto"), "manual" to tr("Manual")),
                        selectedId = if (manualExposure) "manual" else "auto",
                        onSelect = { manualExposure = (it == "manual") },
                    )
                    if (!manualExposure) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            Text(tr("EV"), style = NegsType.edgePrint, color = Palette.muted, modifier = Modifier.weight(1f))
                            Text("%+.1f EV".format(Locale.ROOT, evStops), style = NegsType.numeric, color = Palette.fg)
                        }
                        NegsSlider(
                            value = evStops,
                            valueRange = -2f..2f,
                            neutralValue = 0f,
                            valueLabel = "%+.1f".format(Locale.ROOT, evStops),
                            onValueChange = { evStops = it },
                        )
                    } else {
                        val minIso = isoRange?.lower ?: 100
                        val maxIso = isoRange?.upper ?: 3200
                        val isoChoices = listOf(50, 100, 200, 400, 800, 1600, 3200).filter { it in minIso..maxIso }.ifEmpty { listOf(100, 400, 800) }
                        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text("ISO", style = NegsType.edgePrint, color = Palette.faint, modifier = Modifier.align(Alignment.CenterVertically).padding(end = 4.dp))
                            isoChoices.forEach { iso ->
                                OutlinedChoiceChip("$iso", manualIso == iso) { manualIso = iso }
                            }
                        }
                        val shutterChoices = listOf(30, 60, 125, 250, 500, 1000)
                        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text("S", style = NegsType.edgePrint, color = Palette.faint, modifier = Modifier.align(Alignment.CenterVertically).padding(end = 4.dp))
                            shutterChoices.forEach { denom ->
                                OutlinedChoiceChip("1/$denom", manualShutterDenom == denom) { manualShutterDenom = denom }
                            }
                        }
                    }
                    // Manual Focus (AF / MF)
                    if (minFocusDistance > 0f) {
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(tr("Focus"), style = NegsType.edgePrint, color = Palette.muted)
                            OutlinedChoiceChip("AF", !manualFocus) {
                                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                manualFocus = false
                            }
                            OutlinedChoiceChip("MF", manualFocus) {
                                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                manualFocus = true
                            }
                            Spacer(Modifier.weight(1f))
                            if (manualFocus) {
                                Text(if (focusDistance <= 0.05f) "∞" else "%.1f D".format(Locale.ROOT, focusDistance), style = NegsType.numeric, color = Palette.fg)
                            }
                        }
                        if (manualFocus) {
                            NegsSlider(
                                value = focusDistance,
                                valueRange = 0f..minFocusDistance,
                                neutralValue = 0f,
                                valueLabel = if (focusDistance <= 0.05f) "∞" else "%.1f".format(Locale.ROOT, focusDistance),
                                onValueChange = { focusDistance = it },
                            )
                        }
                    }
                    // Capture resolution + Live stock/preset look
                    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(tr("Res"), style = NegsType.edgePrint, color = Palette.faint, modifier = Modifier.padding(end = 2.dp))
                        availableResolutions.forEach { sz ->
                            val mp = ((sz.width.toLong() * sz.height.toLong()) / 1_000_000.0).roundToInt().coerceAtLeast(1)
                            OutlinedChoiceChip("${mp}MP", selectedResolution == sz) {
                                haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                                selectedResolution = sz
                            }
                        }
                        OutlinedChoiceChip(tr("Live look"), livePreviewLook) {
                            haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                            livePreviewLook = !livePreviewLook
                        }
                    }
                }
            }

            // Loaded roll selector: Stock | Preset sliding shutter switch
            Box(Modifier.padding(horizontal = Space.lg)) {
                SegmentedRail(
                    items = listOf("stock" to tr("Stock"), "preset" to tr("Preset")),
                    selectedId = loadMode,
                    onSelect = { loadMode = it },
                )
            }
            Row(
                Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = Space.lg),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (loadMode == "stock") {
                    availableFilms.forEach { film ->
                        OutlinedChoiceChip(film.name, selectedFilmId == film.id) {
                            selectedFilmId = film.id
                        }
                    }
                } else if (validPresets.isEmpty()) {
                    Text(tr("No presets yet."), color = Palette.faint, fontSize = 12.sp, modifier = Modifier.padding(vertical = 8.dp))
                } else {
                    validPresets.forEach { p ->
                        OutlinedChoiceChip(p.name, selectedPreset?.file == p.file) {
                            selectedPreset = p
                        }
                    }
                }
            }

            // Bottom shutter row: [Last shot thumb]   [Double-ring Shutter]   [Flip lens]
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 28.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Box(
                    Modifier
                        .size(48.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .background(Palette.field)
                        .border(0.8.dp, Palette.hairline, RoundedCornerShape(10.dp))
                        .clickable(enabled = lastFile != null) {
                            val target = lastFile ?: return@clickable
                            val entry = editor.libraryEntries.firstOrNull { it.file.absolutePath == target.absolutePath }
                            onClose()
                            if (entry != null) editor.openLibraryPhoto(entry)
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    val bmp = lastThumb
                    if (bmp != null) {
                        Image(bmp.asImageBitmap(), null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
                    } else if (editor.cameraSessionShots > 0) {
                        Text(if (useRaw && rawSupported) "DNG" else "JPG", style = NegsType.edgePrint, color = Palette.accent)
                    }
                }

                // Tactile mechanical double-ring shutter button
                val interaction = remember { MutableInteractionSource() }
                val pressed by interaction.collectIsPressedAsState()
                val scale by animateFloatAsState(
                    if (pressed) 0.90f else 1f,
                    spring(dampingRatio = 0.62f, stiffness = Spring.StiffnessMedium),
                    label = "shutterScale",
                )
                Box(
                    Modifier
                        .size(72.dp)
                        .scale(scale)
                        .clip(CircleShape)
                        .border(2.5.dp, Palette.fg.copy(alpha = 0.92f), CircleShape)
                        .clickable(interactionSource = interaction, indication = null) {
                            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                            if (countdown > 0) {
                                countdown = 0
                            } else if (timerSec > 0) {
                                countdown = timerSec
                            } else {
                                captureTrigger += 1L
                            }
                        }
                        .padding(6.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Box(
                        Modifier
                            .fillMaxSize()
                            .clip(CircleShape)
                            .background(if (countdown > 0) Palette.halation else Palette.fg),
                    )
                    if (countdown == 0) {
                        Box(
                            Modifier
                                .size(14.dp)
                                .clip(CircleShape)
                                .background(Palette.halation.copy(alpha = 0.85f)),
                        )
                    }
                }

                IconButton(
                    onClick = {
                        haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        frontLens = !frontLens
                    },
                    modifier = Modifier
                        .size(48.dp)
                        .clip(CircleShape)
                        .background(Palette.field.copy(alpha = 0.85f))
                        .border(0.8.dp, Palette.hairline, CircleShape),
                ) {
                    Icon(Icons.Default.Cameraswitch, tr("Switch camera"), tint = Palette.fg, modifier = Modifier.size(22.dp))
                }
            }
        }
    }
}

@SuppressLint("MissingPermission")
@Composable
private fun Camera2Viewfinder(
    context: Context,
    frontLens: Boolean,
    flash: CaptureFlash,
    wantRaw: Boolean,
    manualExposure: Boolean,
    evStops: Float,
    manualIso: Int,
    manualShutterDenom: Int,
    manualFocus: Boolean,
    focusDistance: Float,
    selectedResolution: Size?,
    liveLookKey: String?,
    captureTrigger: Long,
    libraryDir: File,
    onCapabilities: (Boolean, Range<Int>?, Float, List<Size>) -> Unit,
    onError: (String?) -> Unit,
    onCaptured: (File) -> Unit,
    onTapFocus: (Offset) -> Unit,
    modifier: Modifier = Modifier,
) {
    val holder = remember { Camera2Holder(context, libraryDir, onCapabilities, onError, onCaptured) }
    DisposableEffect(Unit) {
        holder.startThread()
        onDispose { holder.release() }
    }
    LaunchedEffect(frontLens, selectedResolution) {
        holder.reopen(frontLens, selectedResolution)
    }
    LaunchedEffect(flash, manualExposure, evStops, manualIso, manualShutterDenom, manualFocus, focusDistance) {
        holder.updatePreview(flash, manualExposure, evStops, manualIso, manualShutterDenom, manualFocus, focusDistance)
    }
    LaunchedEffect(liveLookKey) {
        holder.applyLiveLook(liveLookKey)
    }
    LaunchedEffect(captureTrigger) {
        if (captureTrigger > 0L) {
            holder.takePhoto(wantRaw, flash, manualExposure, evStops, manualIso, manualShutterDenom, manualFocus, focusDistance)
        }
    }

    AndroidView(
        factory = { ctx ->
            TextureView(ctx).apply {
                surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                    override fun onSurfaceTextureAvailable(surface: SurfaceTexture, width: Int, height: Int) {
                        holder.attachTexture(this@apply, frontLens)
                    }
                    override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, width: Int, height: Int) {
                        holder.configureTransform(this@apply, width, height)
                    }
                    override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean {
                        holder.closeCamera()
                        return true
                    }
                    override fun onSurfaceTextureUpdated(surface: SurfaceTexture) {}
                }
            }
        },
        modifier = modifier.pointerInput(Unit) {
            detectTapGestures { offset ->
                onTapFocus(offset)
                holder.triggerTapFocus()
            }
        },
    )
}

private class Camera2Holder(
    private val context: Context,
    private val libraryDir: File,
    private val onCapabilities: (Boolean, Range<Int>?, Float, List<Size>) -> Unit,
    private val onError: (String?) -> Unit,
    private val onCaptured: (File) -> Unit,
) {
    private val manager = context.getSystemService(Context.CAMERA_SERVICE) as CameraManager
    private var thread: HandlerThread? = null
    private var handler: Handler? = null
    private var textureView: TextureView? = null
    private var camera: CameraDevice? = null
    private var session: CameraCaptureSession? = null
    private var jpegReader: ImageReader? = null
    private var rawReader: ImageReader? = null
    private var characteristics: CameraCharacteristics? = null
    private var previewSize: Size = Size(1280, 960)
    private var lastCaptureResult: TotalCaptureResult? = null
    private var hasRaw: Boolean = false
    private var lastFrontLens: Boolean = false
    private var lastResolution: Size? = null
    private var currentFlash: CaptureFlash = CaptureFlash.Off
    private var currentManual: Boolean = false
    private var currentEv: Float = 0f
    private var currentIso: Int = 400
    private var currentShutterDenom: Int = 125
    private var currentManualFocus: Boolean = false
    private var currentFocusDistance: Float = 0f
    private var pendingRawImage: android.media.Image? = null

    fun startThread() {
        val t = HandlerThread("negs-camera2").also { it.start() }
        thread = t
        handler = Handler(t.looper)
    }

    fun attachTexture(tv: TextureView, front: Boolean) {
        textureView = tv
        lastFrontLens = front
        openCamera(front)
    }

    fun reopen(front: Boolean, resolution: Size?) {
        if (lastFrontLens == front && lastResolution == resolution && camera != null) return
        lastFrontLens = front
        lastResolution = resolution
        closeCamera()
        if (textureView?.isAvailable == true) openCamera(front)
    }

    fun applyLiveLook(lookKey: String?) {
        val tv = textureView ?: return
        if (android.os.Build.VERSION.SDK_INT < android.os.Build.VERSION_CODES.S) return
        tv.post {
            if (lookKey == null) {
                tv.setRenderEffect(null)
            } else {
                val lower = lookKey.lowercase(Locale.ROOT)
                val cm = android.graphics.ColorMatrix()
                when {
                    "bw" in lower || "hp5" in lower || "tri-x" in lower || "trix" in lower || "delta" in lower || "ilford" in lower -> {
                        cm.setSaturation(0f)
                        cm.postConcat(android.graphics.ColorMatrix(floatArrayOf(
                            1.12f, 0f, 0f, 0f, -8f,
                            0f, 1.12f, 0f, 0f, -8f,
                            0f, 0f, 1.12f, 0f, -8f,
                            0f, 0f, 0f, 1f, 0f,
                        )))
                    }
                    "cinestill" in lower || "800t" in lower -> {
                        cm.setSaturation(1.08f)
                        cm.postConcat(android.graphics.ColorMatrix(floatArrayOf(
                            0.94f, 0f, 0f, 0f, -4f,
                            0f, 1.02f, 0f, 0f, 2f,
                            0f, 0f, 1.10f, 0f, 8f,
                            0f, 0f, 0f, 1f, 0f,
                        )))
                    }
                    "ektar" in lower || "velvia" in lower -> {
                        cm.setSaturation(1.22f)
                        cm.postConcat(android.graphics.ColorMatrix(floatArrayOf(
                            1.06f, 0f, 0f, 0f, -2f,
                            0f, 1.04f, 0f, 0f, -2f,
                            0f, 0f, 1.04f, 0f, -2f,
                            0f, 0f, 0f, 1f, 0f,
                        )))
                    }
                    else -> {
                        // Subtle warm filmic response for Portra / Gold / presets
                        cm.setSaturation(1.06f)
                        cm.postConcat(android.graphics.ColorMatrix(floatArrayOf(
                            1.05f, 0f, 0f, 0f, 4f,
                            0f, 1.01f, 0f, 0f, 1f,
                            0f, 0f, 0.94f, 0f, -4f,
                            0f, 0f, 0f, 1f, 0f,
                        )))
                    }
                }
                tv.setRenderEffect(android.graphics.RenderEffect.createColorFilterEffect(android.graphics.ColorMatrixColorFilter(cm)))
            }
        }
    }

    @SuppressLint("MissingPermission")
    private fun openCamera(front: Boolean) {
        val h = handler ?: return
        try {
            val wantedFacing = if (front) CameraCharacteristics.LENS_FACING_FRONT else CameraCharacteristics.LENS_FACING_BACK
            val camId = manager.cameraIdList.firstOrNull { id ->
                manager.getCameraCharacteristics(id).get(CameraCharacteristics.LENS_FACING) == wantedFacing
            } ?: manager.cameraIdList.firstOrNull() ?: return
            val chars = manager.getCameraCharacteristics(camId)
            characteristics = chars
            val caps = chars.get(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES) ?: IntArray(0)
            hasRaw = caps.contains(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES_RAW)
            val isoRange = chars.get(CameraCharacteristics.SENSOR_INFO_SENSITIVITY_RANGE)
            val minFocus = chars.get(CameraCharacteristics.LENS_INFO_MINIMUM_FOCUS_DISTANCE) ?: 0f

            val map = chars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP) ?: return
            val allJpeg = map.getOutputSizes(ImageFormat.JPEG).orEmpty().sortedByDescending { it.width.toLong() * it.height.toLong() }
            val jpegChoices = buildList {
                if (allJpeg.isNotEmpty()) add(allJpeg.first())
                for (targetMp in listOf(12_000_000L, 8_000_000L, 2_000_000L)) {
                    val match = allJpeg.minByOrNull { kotlin.math.abs(it.width.toLong() * it.height.toLong() - targetMp) }
                    if (match != null && match !in this) add(match)
                }
            }
            onCapabilities(hasRaw, isoRange, minFocus, jpegChoices)

            val previews = map.getOutputSizes(SurfaceTexture::class.java).orEmpty()
            // Use a fast 1280x960-ish preview buffer for responsive live look rendering
            previewSize = previews.minByOrNull { kotlin.math.abs(it.width * it.height - 1280 * 960) } ?: Size(1280, 960)
            val jpegSize = lastResolution?.takeIf { it in jpegChoices } ?: jpegChoices.firstOrNull() ?: Size(1920, 1080)
            jpegReader?.close()
            jpegReader = ImageReader.newInstance(jpegSize.width, jpegSize.height, ImageFormat.JPEG, 2).apply {
                setOnImageAvailableListener({ r ->
                    val img = r.acquireLatestImage() ?: return@setOnImageAvailableListener
                    img.use {
                        val buf = it.planes[0].buffer
                        val bytes = ByteArray(buf.remaining())
                        buf.get(bytes)
                        libraryDir.mkdirs()
                        val file = File(libraryDir, "NEGS_${timestamp()}.jpg")
                        file.writeBytes(bytes)
                        onCaptured(file)
                    }
                }, h)
            }
            rawReader?.close()
            rawReader = if (hasRaw) {
                val rawSize = map.getOutputSizes(ImageFormat.RAW_SENSOR).orEmpty().maxByOrNull { it.width.toLong() * it.height.toLong() }
                rawSize?.let { sz ->
                    ImageReader.newInstance(sz.width, sz.height, ImageFormat.RAW_SENSOR, 2).apply {
                        setOnImageAvailableListener({ r ->
                            val img = r.acquireLatestImage() ?: return@setOnImageAvailableListener
                            pendingRawImage?.close()
                            pendingRawImage = img
                            tryWriteDng()
                        }, h)
                    }
                }
            } else null

            onError(null)
            manager.openCamera(camId, object : CameraDevice.StateCallback() {
                override fun onOpened(dev: CameraDevice) {
                    camera = dev
                    startPreviewSession(dev)
                }
                override fun onDisconnected(dev: CameraDevice) { dev.close(); camera = null }
                override fun onError(dev: CameraDevice, error: Int) {
                    dev.close()
                    camera = null
                    onError("Camera error ($error)")
                }
            }, h)
        } catch (e: Exception) {
            onError(e.message ?: "Camera unavailable")
        }
    }

    private fun startPreviewSession(dev: CameraDevice) {
        val tv = textureView ?: return
        val st = tv.surfaceTexture ?: return
        st.setDefaultBufferSize(previewSize.width, previewSize.height)
        val previewSurface = Surface(st)
        val outputs = mutableListOf(previewSurface)
        jpegReader?.surface?.let(outputs::add)
        rawReader?.surface?.let(outputs::add)
        @Suppress("DEPRECATION")
        dev.createCaptureSession(outputs, object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(s: CameraCaptureSession) {
                session = s
                tv.post { configureTransform(tv, tv.width, tv.height) }
                updatePreview(currentFlash, currentManual, currentEv, currentIso, currentShutterDenom, currentManualFocus, currentFocusDistance)
            }
            override fun onConfigureFailed(s: CameraCaptureSession) {
                onError("Preview session failed")
            }
        }, handler)
    }

    fun configureTransform(tv: TextureView, viewWidth: Int, viewHeight: Int) {
        if (viewWidth == 0 || viewHeight == 0) return
        val matrix = Matrix()
        val scale = maxOf(
            viewHeight.toFloat() / previewSize.width.toFloat(),
            viewWidth.toFloat() / previewSize.height.toFloat(),
        )
        val postW = previewSize.height * scale
        val postH = previewSize.width * scale
        matrix.setRectToRect(
            RectF(0f, 0f, viewWidth.toFloat(), viewHeight.toFloat()),
            RectF(0f, 0f, postW, postH),
            Matrix.ScaleToFit.FILL,
        )
        matrix.postTranslate((viewWidth - postW) * 0.5f, (viewHeight - postH) * 0.5f)
        tv.setTransform(matrix)
    }

    private fun applyControls(
        b: CaptureRequest.Builder,
        flash: CaptureFlash,
        manual: Boolean,
        ev: Float,
        iso: Int,
        shutterDenom: Int,
        manualFocus: Boolean,
        focusDistance: Float,
    ) {
        if (manualFocus) {
            b.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_OFF)
            b.set(CaptureRequest.LENS_FOCUS_DISTANCE, focusDistance)
        } else {
            b.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
        }
        if (manual) {
            b.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_OFF)
            b.set(CaptureRequest.SENSOR_SENSITIVITY, iso)
            b.set(CaptureRequest.SENSOR_EXPOSURE_TIME, (1_000_000_000L / shutterDenom.coerceAtLeast(1)))
        } else {
            val aeMode = when (flash) {
                CaptureFlash.Off -> CaptureRequest.CONTROL_AE_MODE_ON
                CaptureFlash.Auto -> CaptureRequest.CONTROL_AE_MODE_ON_AUTO_FLASH
                CaptureFlash.On -> CaptureRequest.CONTROL_AE_MODE_ON_ALWAYS_FLASH
            }
            b.set(CaptureRequest.CONTROL_AE_MODE, aeMode)
            val step = characteristics?.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_STEP)?.toFloat() ?: (1f / 3f)
            val compRange = characteristics?.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_RANGE)
            val rawIdx = (ev / step).roundToInt()
            val clamped = compRange?.clamp(rawIdx) ?: rawIdx
            b.set(CaptureRequest.CONTROL_AE_EXPOSURE_COMPENSATION, clamped)
        }
    }

    fun updatePreview(
        flash: CaptureFlash,
        manual: Boolean,
        ev: Float,
        iso: Int,
        shutterDenom: Int,
        manualFocus: Boolean,
        focusDistance: Float,
    ) {
        currentFlash = flash
        currentManual = manual
        currentEv = ev
        currentIso = iso
        currentShutterDenom = shutterDenom
        currentManualFocus = manualFocus
        currentFocusDistance = focusDistance
        val dev = camera ?: return
        val s = session ?: return
        val st = textureView?.surfaceTexture ?: return
        runCatching {
            val b = dev.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW)
            b.addTarget(Surface(st))
            applyControls(b, flash, manual, ev, iso, shutterDenom, manualFocus, focusDistance)
            s.setRepeatingRequest(b.build(), null, handler)
        }
    }

    fun triggerTapFocus() {
        val dev = camera ?: return
        val s = session ?: return
        val st = textureView?.surfaceTexture ?: return
        val arraySize = characteristics?.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE) ?: return
        val cx = arraySize.centerX()
        val cy = arraySize.centerY()
        val half = minOf(arraySize.width(), arraySize.height()) / 10
        val rect = MeteringRectangle(cx - half, cy - half, half * 2, half * 2, MeteringRectangle.METERING_WEIGHT_MAX)
        runCatching {
            val b = dev.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW)
            b.addTarget(Surface(st))
            applyControls(b, currentFlash, currentManual, currentEv, currentIso, currentShutterDenom, false, 0f)
            b.set(CaptureRequest.CONTROL_AF_REGIONS, arrayOf(rect))
            b.set(CaptureRequest.CONTROL_AE_REGIONS, arrayOf(rect))
            b.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_START)
            s.capture(b.build(), null, handler)
        }
    }

    fun takePhoto(
        wantRaw: Boolean,
        flash: CaptureFlash,
        manual: Boolean,
        ev: Float,
        iso: Int,
        shutterDenom: Int,
        manualFocus: Boolean,
        focusDistance: Float,
    ) {
        val dev = camera ?: return
        val s = session ?: return
        val useDng = wantRaw && hasRaw && rawReader != null
        val targetSurface = (if (useDng) rawReader?.surface else jpegReader?.surface) ?: return
        runCatching {
            val b = dev.createCaptureRequest(CameraDevice.TEMPLATE_STILL_CAPTURE)
            b.addTarget(targetSurface)
            applyControls(b, flash, manual, ev, iso, shutterDenom, manualFocus, focusDistance)
            val sensorOrient = characteristics?.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
            b.set(CaptureRequest.JPEG_ORIENTATION, sensorOrient)
            b.set(CaptureRequest.JPEG_QUALITY, 95.toByte())
            lastCaptureResult = null
            s.capture(b.build(), object : CameraCaptureSession.CaptureCallback() {
                override fun onCaptureCompleted(session: CameraCaptureSession, request: CaptureRequest, result: TotalCaptureResult) {
                    if (useDng) {
                        lastCaptureResult = result
                        tryWriteDng()
                    }
                }
            }, handler)
        }.onFailure { e -> onError(e.message ?: "Capture failed") }
    }

    private fun tryWriteDng() {
        val img = pendingRawImage ?: return
        val res = lastCaptureResult ?: return
        val chars = characteristics ?: return
        pendingRawImage = null
        lastCaptureResult = null
        runCatching {
            libraryDir.mkdirs()
            val file = File(libraryDir, "NEGS_${timestamp()}.dng")
            DngCreator(chars, res).use { creator ->
                val orient = chars.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
                creator.setOrientation(
                    when (orient) {
                        90 -> android.media.ExifInterface.ORIENTATION_ROTATE_90
                        180 -> android.media.ExifInterface.ORIENTATION_ROTATE_180
                        270 -> android.media.ExifInterface.ORIENTATION_ROTATE_270
                        else -> android.media.ExifInterface.ORIENTATION_NORMAL
                    },
                )
                file.outputStream().use { out -> creator.writeImage(out, img) }
            }
            onCaptured(file)
        }.onFailure { e -> onError(e.message ?: "DNG save failed") }
            .also { img.close() }
    }

    fun closeCamera() {
        runCatching { session?.close() }
        session = null
        runCatching { camera?.close() }
        camera = null
        pendingRawImage?.close()
        pendingRawImage = null
        rawReader?.close()
        rawReader = null
        jpegReader?.close()
        jpegReader = null
    }

    fun release() {
        closeCamera()
        thread?.quitSafely()
        thread = null
        handler = null
    }

    private fun timestamp(): String = SimpleDateFormat("yyyyMMdd_HHmmss_SSS", Locale.ROOT).format(Date())
}
