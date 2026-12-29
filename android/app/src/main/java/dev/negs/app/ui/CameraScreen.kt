package dev.negs.app.ui

import android.opengl.GLSurfaceView
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.HapticFeedbackConstants
import android.view.Surface
import android.view.View
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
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
import androidx.compose.material.icons.filled.Cameraswitch
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.FilterBAndW
import androidx.compose.material.icons.filled.FlashAuto
import androidx.compose.material.icons.filled.FlashOff
import androidx.compose.material.icons.filled.FlashOn
import androidx.compose.material.icons.filled.GridOff
import androidx.compose.material.icons.filled.GridOn
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material.icons.filled.Style
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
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
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import dev.negs.app.Camera2Controller
import dev.negs.app.CameraLens
import dev.negs.app.CameraPreviewRenderer
import dev.negs.app.CaptureFormat
import dev.negs.app.CapturedPhoto
import dev.negs.app.Editor
import dev.negs.app.ExposureMath
import dev.negs.app.ExposureSettings
import dev.negs.app.FlashMode
import dev.negs.app.GridMode
import dev.negs.app.LensFacing
import dev.negs.app.MainActivity
import dev.negs.app.Stock
import dev.negs.app.tr
import kotlinx.coroutines.delay
import kotlin.math.roundToInt

/**
 * Full-screen native Camera2 viewfinder with:
 * - Multi-lens physical switching (`0.6×`, `1×`, `3×`, `9.8×`, …) with animated transitions
 * - Native `RAW_SENSOR` (`DngCreator` DNG) and `JPEG` still capture
 * - Live zero-copy GLES 3.0 3D LUT film preview driven by the engine
 * - Upright aspect-correct preview and adaptive layout in both portrait and landscape
 * - Proper pause/resume recovery across screen lock and app switching
 * - Deterministic layered Back navigation
 */
@Composable
fun CameraScreen(
    editor: Editor,
    onClose: () -> Unit,
    onCaptured: (CapturedPhoto) -> Unit,
) {
    val context = LocalContext.current
    val hapticView = LocalView.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val configuration = LocalConfiguration.current
    val mainHandler = remember { Handler(Looper.getMainLooper()) }
    val controller = remember { Camera2Controller(context.applicationContext) }

    val catalog by controller.catalog.collectAsState()
    val telemetry by controller.telemetry.collectAsState()
    val previewGeo by controller.previewGeometry.collectAsState()
    val capturing by controller.capturing.collectAsState()
    val cameraError by controller.error.collectAsState()

    var facing by rememberSaveable { mutableStateOf(LensFacing.Back) }
    var selectedBackIdx by rememberSaveable { mutableIntStateOf(-1) }
    var selectedFrontIdx by rememberSaveable { mutableIntStateOf(0) }
    var flashMode by rememberSaveable { mutableStateOf(FlashMode.Off) }
    var showProControls by rememberSaveable { mutableStateOf(false) }
    var showLandscapeFilms by rememberSaveable { mutableStateOf(false) }
    var optionsMenu by remember { mutableStateOf(false) }
    var exposure by remember { mutableStateOf(ExposureSettings()) }
    var shutterFlash by remember { mutableStateOf(false) }
    var lastShot by remember { mutableStateOf<CapturedPhoto?>(null) }
    var quickShotCount by remember { mutableIntStateOf(0) }
    var shotMessage by remember { mutableStateOf<String?>(null) }
    var focusPoint by remember { mutableStateOf<Offset?>(null) }
    var viewSize by remember { mutableStateOf(IntSize.Zero) }

    // Lens switch animation state
    var isSwitchingLens by remember { mutableStateOf(false) }
    var switchZoomingIn by remember { mutableStateOf(true) }
    var switchingLabel by remember { mutableStateOf("") }

    var glViewRef by remember { mutableStateOf<GLSurfaceView?>(null) }
    val renderer = remember {
        CameraPreviewRenderer(
            requestRender = { glViewRef?.requestRender() },
            displayRotationProvider = { controller.currentDisplayRotationDegrees() },
            onSurfaceReady = { surface: Surface, st -> controller.attachPreviewSurface(surface, st) },
            onFirstFrameAfterSwitch = { mainHandler.post { isSwitchingLens = false } },
        )
    }

    val activeLenses = if (facing == LensFacing.Back) catalog.backLenses else catalog.frontLenses
    val activeIdx = if (facing == LensFacing.Back) {
        if (selectedBackIdx in activeLenses.indices) selectedBackIdx else catalog.defaultBackIndex
    } else {
        selectedFrontIdx.coerceIn(0, (activeLenses.size - 1).coerceAtLeast(0))
    }
    val activeLens: CameraLens? = activeLenses.getOrNull(activeIdx)
    val effectiveFormat = if (editor.cameraPreferRaw && activeLens?.supportsRaw == true) {
        CaptureFormat.RawDng
    } else {
        CaptureFormat.Jpeg
    }

    val latestLens by rememberUpdatedState(activeLens)
    val latestFormat by rememberUpdatedState(effectiveFormat)

    // Start/pause/resume Camera2 cleanly across lock screen & app switching.
    DisposableEffect(lifecycleOwner) {
        controller.start()
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_RESUME -> {
                    glViewRef?.onResume()
                    renderer.setPreviewGeometry(
                        width = previewGeo.first,
                        height = previewGeo.second,
                        sensorOrientationDeg = previewGeo.third,
                        displayRotationDeg = controller.currentDisplayRotationDegrees(),
                    )
                    controller.resumeCamera(latestLens, latestFormat, renderer.currentSurface())
                }
                Lifecycle.Event.ON_PAUSE -> {
                    controller.pauseCamera()
                    glViewRef?.onPause()
                }
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            glViewRef?.queueEvent { renderer.release() }
            controller.stop()
        }
    }

    // Initialize default back lens once discovered.
    LaunchedEffect(catalog) {
        if (selectedBackIdx !in catalog.backLenses.indices && catalog.backLenses.isNotEmpty()) {
            selectedBackIdx = catalog.defaultBackIndex
        }
    }

    // Open selected lens / format.
    LaunchedEffect(activeLens?.id, effectiveFormat) {
        val lens = activeLens ?: return@LaunchedEffect
        exposure = ExposureSettings(
            manual = exposure.manual,
            evSteps = 0,
            iso = exposure.iso.coerceIn(lens.minIso, lens.maxIso),
            shutterNs = exposure.shutterNs.coerceIn(lens.minExposureNs, lens.maxExposureNs),
            manualFocus = exposure.manualFocus && lens.minFocusDistance > 0f,
            focusDistance = exposure.focusDistance.coerceIn(0f, lens.minFocusDistance.coerceAtLeast(0f)),
        )
        controller.updateExposure(exposure)
        controller.openLens(lens, effectiveFormat)
    }

    // Refresh preview orientation/aspect on both geometry changes and device rotation.
    LaunchedEffect(previewGeo, configuration.orientation) {
        renderer.setPreviewGeometry(
            width = previewGeo.first,
            height = previewGeo.second,
            sensorOrientationDeg = previewGeo.third,
            displayRotationDeg = controller.currentDisplayRotationDegrees(),
        )
    }

    // Load live 3D LUT when the selected film/paper changes.
    LaunchedEffect(editor.edit.film, editor.edit.paper, editor.cameraLiveLut) {
        renderer.setLutEnabled(editor.cameraLiveLut)
        if (editor.cameraLiveLut) {
            val lut = editor.previewLutForCurrentFilm()
            renderer.setLut(lut)
        }
    }

    // Drive GPU focus peaking whenever manual focus is active.
    LaunchedEffect(exposure.manualFocus, editor.cameraFocusPeaking) {
        renderer.setFocusPeakingEnabled(exposure.manualFocus && editor.cameraFocusPeaking)
    }

    // Safety timeout for lens-switch animation in case a camera takes unusually long.
    LaunchedEffect(isSwitchingLens) {
        if (isSwitchingLens) {
            delay(650)
            isSwitchingLens = false
        }
    }

    // Auto-clear focus reticle and shutter flash.
    LaunchedEffect(focusPoint) {
        if (focusPoint != null) {
            delay(1800)
            focusPoint = null
        }
    }
    LaunchedEffect(shutterFlash) {
        if (shutterFlash) {
            delay(90)
            shutterFlash = false
        }
    }
    LaunchedEffect(shotMessage) {
        if (shotMessage != null) {
            delay(2200)
            shotMessage = null
        }
    }

    val selectBackLens: (Int) -> Unit = { idx ->
        if (idx in catalog.backLenses.indices && idx != activeIdx) {
            val prev = activeLens
            val next = catalog.backLenses[idx]
            switchZoomingIn = (prev == null) || (next.equiv35mm >= prev.equiv35mm)
            switchingLabel = "${next.focalLabel} · ${next.zoomLabel}"
            isSwitchingLens = true
            cameraHapticDetent(hapticView)
            renderer.notifyLensSwitching()
            selectedBackIdx = idx
        }
    }

    val switchFacing: () -> Unit = {
        val nextFacing = if (facing == LensFacing.Back) LensFacing.Front else LensFacing.Back
        val nextLens = if (nextFacing == LensFacing.Back) {
            catalog.backLenses.getOrNull(selectedBackIdx) ?: catalog.defaultBack
        } else {
            catalog.frontLenses.getOrNull(selectedFrontIdx) ?: catalog.frontLenses.firstOrNull()
        }
        switchZoomingIn = false
        switchingLabel = nextLens?.focalLabel ?: ""
        isSwitchingLens = true
        cameraHapticDetent(hapticView)
        renderer.notifyLensSwitching()
        facing = nextFacing
    }

    val fireShutter = {
        if (!capturing && activeLens != null) {
            cameraHapticDetent(hapticView)
            shutterFlash = true
            controller.capture(
                saveToGallery = editor.cameraSaveToGallery,
                onSaved = { shot ->
                    mainHandler.post {
                        cameraHapticConfirm(hapticView)
                        lastShot = shot
                        if (editor.cameraQuickShoot) {
                            quickShotCount += 1
                            shotMessage = if (shot.isRaw) tr("RAW saved") else tr("Photo saved")
                        } else {
                            onCaptured(shot)
                        }
                    }
                },
                onError = { err ->
                    mainHandler.post {
                        cameraHapticReject(hapticView)
                        shotMessage = err
                    }
                },
            )
        }
    }

    // Hardware volume-down shutter key.
    DisposableEffect(context, capturing, activeLens, editor.cameraQuickShoot, editor.cameraSaveToGallery) {
        val activity = context as? MainActivity
        activity?.onVolumeShutter = fireShutter
        onDispose { activity?.onVolumeShutter = null }
    }

    // Deterministic layered Back button handling.
    BackHandler {
        when {
            optionsMenu -> optionsMenu = false
            showLandscapeFilms -> showLandscapeFilms = false
            showProControls -> showProControls = false
            else -> onClose()
        }
    }

    val films = remember(editor.catalog, editor.favoriteFilms, editor.edit.film) {
        val cat = editor.catalog ?: return@remember emptyList()
        val favs = editor.favoriteFilms.mapNotNull { cat.stock(it) }
        val others = cat.films.filter { it.id !in editor.favoriteFilms }
        val cur = cat.stock(editor.edit.film)
        buildList {
            if (cur != null && cur !in favs) add(cur)
            addAll(favs)
            addAll(others.take(18))
        }
    }

    val telemetryText = remember(telemetry, activeLens) {
        val isoText = telemetry.iso?.let { "ISO $it" } ?: "ISO —"
        val shutterText = telemetry.shutterNs?.let { ExposureMath.formatShutter(it) } ?: "—"
        val apText = telemetry.aperture?.let {
            val t = (it * 10f).roundToInt()
            if (t % 10 == 0) "f/${t / 10}" else "f/${t / 10}.${t % 10}"
        } ?: activeLens?.apertureLabel.orEmpty()
        val focalText = activeLens?.focalLabel.orEmpty()
        listOf(isoText, shutterText, apText, focalText).filter { it.isNotEmpty() }.joinToString("  ·  ")
    }

    val flashAlpha by animateFloatAsState(
        targetValue = if (shutterFlash) 0.55f else 0f,
        animationSpec = tween(durationMillis = if (shutterFlash) 35 else 160),
        label = "shutterFlash",
    )
    val lensScale by animateFloatAsState(
        targetValue = when {
            !isSwitchingLens -> 1f
            switchZoomingIn -> 1.07f
            else -> 0.94f
        },
        animationSpec = spring(dampingRatio = 0.72f, stiffness = 420f),
        label = "lensScale",
    )
    val lensCurtainAlpha by animateFloatAsState(
        targetValue = if (isSwitchingLens) 0.45f else 0f,
        animationSpec = tween(durationMillis = if (isSwitchingLens) 90 else 190),
        label = "lensCurtain",
    )

    val cycleFlash: () -> Unit = {
        flashMode = when (flashMode) {
            FlashMode.Off -> FlashMode.Auto
            FlashMode.Auto -> FlashMode.On
            FlashMode.On -> FlashMode.Off
        }
        controller.updateFlash(flashMode)
    }

    val cycleGrid: () -> Unit = {
        val next = when (editor.cameraGrid) {
            GridMode.Off -> GridMode.Thirds
            GridMode.Thirds -> GridMode.Golden
            GridMode.Golden -> GridMode.Off
        }
        editor.chooseCameraGrid(next)
    }

    BoxWithConstraints(
        Modifier
            .fillMaxSize()
            .background(Color.Black),
    ) {
        val isLandscape = maxWidth > maxHeight
        val bannerText = cameraError ?: shotMessage

        val viewfinderContent: @Composable (Modifier) -> Unit = { vfMod ->
            Box(vfMod.clip(RoundedCornerShape(0.dp))) {
                AndroidView(
                    factory = { ctx ->
                        GLSurfaceView(ctx).apply {
                            setEGLContextClientVersion(3)
                            preserveEGLContextOnPause = true
                            setRenderer(renderer)
                            renderMode = GLSurfaceView.RENDERMODE_WHEN_DIRTY
                            glViewRef = this
                        }
                    },
                    modifier = Modifier
                        .fillMaxSize()
                        .graphicsLayer {
                            scaleX = lensScale
                            scaleY = lensScale
                        }
                        .onSizeChanged { viewSize = it }
                        .pointerInput(activeLens?.id, viewSize) {
                            detectTapGestures { offset ->
                                if (viewSize.width > 0 && viewSize.height > 0) {
                                    focusPoint = offset
                                    controller.triggerFocusAndMeter(
                                        normX = offset.x / viewSize.width.toFloat(),
                                        normY = offset.y / viewSize.height.toFloat(),
                                    )
                                }
                            }
                        },
                )

                if (editor.cameraGrid != GridMode.Off) {
                    GridOverlay(editor.cameraGrid, Modifier.fillMaxSize())
                }

                // Focus reticle
                focusPoint?.let { pt ->
                    val halfPx = with(LocalDensity.current) { 30.dp.toPx() }
                    Box(
                        Modifier
                            .offset { IntOffset((pt.x - halfPx).roundToInt(), (pt.y - halfPx).roundToInt()) }
                            .size(60.dp)
                            .border(1.5.dp, Palette.accent, RoundedCornerShape(6.dp)),
                    )
                }

                // Frosted lens-switch curtain + focal badge
                if (lensCurtainAlpha > 0.01f) {
                    Box(
                        Modifier
                            .fillMaxSize()
                            .background(Color.Black.copy(alpha = lensCurtainAlpha)),
                        contentAlignment = Alignment.Center,
                    ) {
                        if (switchingLabel.isNotEmpty()) {
                            Surface(
                                color = Palette.panel.copy(alpha = 0.85f),
                                shape = RoundedCornerShape(16.dp),
                                border = BorderStroke(1.dp, Palette.accent.copy(alpha = 0.6f)),
                            ) {
                                Text(
                                    switchingLabel,
                                    color = Palette.accent,
                                    fontSize = 13.sp,
                                    fontWeight = FontWeight.SemiBold,
                                    fontFamily = FontFamily.Monospace,
                                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 6.dp),
                                )
                            }
                        }
                    }
                }

                // Shutter flash
                if (flashAlpha > 0f) {
                    Box(Modifier.fillMaxSize().background(Color.White.copy(alpha = flashAlpha)))
                }
            }
        }

        if (isLandscape) {
            // ---- Adaptive 3-column Landscape Pro Layout ----
            Row(Modifier.fillMaxSize()) {
                // Left slim utility rail
                Column(
                    Modifier
                        .fillMaxHeight()
                        .width(56.dp)
                        .background(Color.Black.copy(alpha = 0.72f))
                        .statusBarsPadding()
                        .navigationBarsPadding()
                        .padding(vertical = 8.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.SpaceBetween,
                ) {
                    IconButton(onClick = onClose, modifier = Modifier.size(40.dp)) {
                        Icon(Icons.Default.Close, tr("Close"), tint = Palette.fg, modifier = Modifier.size(22.dp))
                    }
                    FormatPill(
                        activeLens = activeLens,
                        effectiveFormat = effectiveFormat,
                        onClick = {
                            val next = !editor.cameraPreferRaw
                            cameraHapticToggle(hapticView, next)
                            editor.chooseCameraPreferRaw(next)
                        },
                    )
                    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        if (activeLens?.hasFlash == true && !exposure.manual) {
                            FlashButton(flashMode) { cameraHapticTick(hapticView); cycleFlash() }
                        }
                        GridButton(editor.cameraGrid) { cameraHapticTick(hapticView); cycleGrid() }
                        LutButton(editor.cameraLiveLut) {
                            val next = !editor.cameraLiveLut
                            cameraHapticToggle(hapticView, next)
                            editor.chooseCameraLiveLut(next)
                        }
                        CameraOptionsButton(
                            editor = editor,
                            expanded = optionsMenu,
                            onExpandedChange = { optionsMenu = it },
                        )
                    }
                }

                // Center unobstructed viewfinder
                Box(Modifier.weight(1f).fillMaxHeight()) {
                    viewfinderContent(Modifier.fillMaxSize())

                    // Floating top telemetry pill
                    Surface(
                        color = Color.Black.copy(alpha = 0.55f),
                        shape = RoundedCornerShape(12.dp),
                        modifier = Modifier
                            .align(Alignment.TopCenter)
                            .statusBarsPadding()
                            .padding(top = 8.dp),
                    ) {
                        Text(
                            telemetryText,
                            color = Palette.muted,
                            fontSize = 11.sp,
                            fontFamily = FontFamily.Monospace,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
                        )
                    }

                    // Toast / error banner
                    if (bannerText != null) {
                        StatusBanner(
                            text = bannerText,
                            isError = cameraError != null,
                            modifier = Modifier
                                .align(Alignment.TopCenter)
                                .statusBarsPadding()
                                .padding(top = 40.dp, start = 16.dp, end = 16.dp),
                        )
                    }

                    // Optional bottom overlay: film strip or pro controls (only when opened)
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .align(Alignment.BottomCenter),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        AnimatedVisibility(visible = showLandscapeFilms && films.isNotEmpty(), enter = fadeIn(), exit = fadeOut()) {
                            Surface(
                                color = Color.Black.copy(alpha = 0.78f),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                FilmStrip(films, editor.edit.film) { id -> editor.chooseFilm(id) }
                            }
                        }
                        AnimatedVisibility(visible = showProControls && activeLens != null, enter = fadeIn(), exit = fadeOut()) {
                            activeLens?.let { lens ->
                                Surface(
                                    color = Color.Black.copy(alpha = 0.78f),
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    ProControlsPanel(
                                        lens = lens,
                                        exposure = exposure,
                                        focusPeaking = editor.cameraFocusPeaking,
                                        onToggleFocusPeaking = {
                                            val next = !editor.cameraFocusPeaking
                                            cameraHapticToggle(hapticView, next)
                                            editor.chooseCameraFocusPeaking(next)
                                        },
                                    ) { next ->
                                        exposure = next
                                        controller.updateExposure(next)
                                    }
                                }
                            }
                        }
                    }
                }

                // Right vertical camera rail: inner lens column + outer shutter column
                Row(
                    Modifier
                        .fillMaxHeight()
                        .background(Color.Black.copy(alpha = 0.72f))
                        .statusBarsPadding()
                        .navigationBarsPadding()
                        .padding(horizontal = 8.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (facing == LensFacing.Back && catalog.backLenses.size > 1) {
                        Column(
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            catalog.backLenses.asReversed().forEach { lens ->
                                val idx = catalog.backLenses.indexOf(lens)
                                LensPill(
                                    lens = lens,
                                    selected = idx == activeIdx,
                                    onClick = { selectBackLens(idx) },
                                )
                            }
                        }
                    }

                    Column(
                        Modifier.fillMaxHeight().width(76.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            IconButton(
                                onClick = {
                                    val next = !showLandscapeFilms
                                    cameraHapticToggle(hapticView, next)
                                    showLandscapeFilms = next
                                    if (showLandscapeFilms) showProControls = false
                                },
                                modifier = Modifier
                                    .size(36.dp)
                                    .clip(CircleShape)
                                    .background(if (showLandscapeFilms) Palette.accent.copy(alpha = 0.25f) else Palette.field.copy(alpha = 0.65f)),
                            ) {
                                Icon(
                                    Icons.Default.Style,
                                    tr("Film stock"),
                                    tint = if (showLandscapeFilms) Palette.accent else Palette.fg,
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                            if (catalog.frontLenses.isNotEmpty() && catalog.backLenses.isNotEmpty()) {
                                IconButton(
                                    onClick = switchFacing,
                                    modifier = Modifier
                                        .size(36.dp)
                                        .clip(CircleShape)
                                        .background(Palette.field.copy(alpha = 0.65f)),
                                ) {
                                    Icon(Icons.Default.Cameraswitch, tr("Switch camera"), tint = Palette.fg, modifier = Modifier.size(18.dp))
                                }
                            }
                        }

                        ShutterButton(
                            capturing = capturing,
                            enabled = !capturing && activeLens != null,
                            isRaw = effectiveFormat == CaptureFormat.RawDng,
                            onClick = fireShutter,
                        )

                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            LastShotButton(
                                shot = lastShot,
                                quickShotCount = quickShotCount,
                                onClick = { lastShot?.let(onCaptured) },
                            )
                            IconButton(
                                onClick = {
                                    val next = !showProControls
                                    cameraHapticToggle(hapticView, next)
                                    showProControls = next
                                    if (showProControls) showLandscapeFilms = false
                                },
                                modifier = Modifier
                                    .size(36.dp)
                                    .clip(CircleShape)
                                    .background(if (showProControls) Palette.accent.copy(alpha = 0.25f) else Palette.field.copy(alpha = 0.65f)),
                            ) {
                                Icon(
                                    Icons.Default.Tune,
                                    tr("Pro controls"),
                                    tint = if (showProControls) Palette.accent else Palette.fg,
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                        }
                    }
                }
            }
        } else {
            // ---- Portrait Layout ----
            viewfinderContent(Modifier.fillMaxSize())

            // Top HUD
            Column(
                Modifier
                    .fillMaxWidth()
                    .align(Alignment.TopCenter)
                    .background(Color.Black.copy(alpha = 0.45f))
                    .statusBarsPadding()
                    .padding(horizontal = 6.dp, vertical = 4.dp),
            ) {
                Row(
                    Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(onClick = onClose, modifier = Modifier.size(40.dp)) {
                        Icon(Icons.Default.Close, tr("Close"), tint = Palette.fg, modifier = Modifier.size(22.dp))
                    }
                    FormatPill(
                        activeLens = activeLens,
                        effectiveFormat = effectiveFormat,
                        onClick = {
                            val next = !editor.cameraPreferRaw
                            cameraHapticToggle(hapticView, next)
                            editor.chooseCameraPreferRaw(next)
                        },
                    )
                    Spacer(Modifier.weight(1f))
                    if (activeLens?.hasFlash == true && !exposure.manual) {
                        FlashButton(flashMode) { cameraHapticTick(hapticView); cycleFlash() }
                    }
                    GridButton(editor.cameraGrid) { cameraHapticTick(hapticView); cycleGrid() }
                    LutButton(editor.cameraLiveLut) {
                        val next = !editor.cameraLiveLut
                        cameraHapticToggle(hapticView, next)
                        editor.chooseCameraLiveLut(next)
                    }
                    CameraOptionsButton(
                        editor = editor,
                        expanded = optionsMenu,
                        onExpandedChange = { optionsMenu = it },
                    )
                }
                Row(
                    Modifier.fillMaxWidth().padding(bottom = 2.dp),
                    horizontalArrangement = Arrangement.Center,
                ) {
                    Text(
                        telemetryText,
                        color = Palette.muted,
                        fontSize = 11.sp,
                        fontFamily = FontFamily.Monospace,
                    )
                }
            }

            if (bannerText != null) {
                StatusBanner(
                    text = bannerText,
                    isError = cameraError != null,
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .statusBarsPadding()
                        .padding(top = 74.dp, start = 16.dp, end = 16.dp),
                )
            }

            // Bottom Controls Deck
            Column(
                Modifier
                    .fillMaxWidth()
                    .align(Alignment.BottomCenter)
                    .background(Color.Black.copy(alpha = 0.72f))
                    .navigationBarsPadding()
                    .padding(top = 8.dp, bottom = 12.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                if (films.isNotEmpty()) {
                    FilmStrip(films, editor.edit.film) { id -> editor.chooseFilm(id) }
                }

                AnimatedVisibility(visible = showProControls && activeLens != null) {
                    activeLens?.let { lens ->
                        ProControlsPanel(
                            lens = lens,
                            exposure = exposure,
                            focusPeaking = editor.cameraFocusPeaking,
                            onToggleFocusPeaking = {
                                val next = !editor.cameraFocusPeaking
                                cameraHapticToggle(hapticView, next)
                                editor.chooseCameraFocusPeaking(next)
                            },
                            onChange = { next ->
                                exposure = next
                                controller.updateExposure(next)
                            },
                        )
                    }
                }

                if (facing == LensFacing.Back && catalog.backLenses.size > 1) {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.padding(top = 6.dp, bottom = 10.dp),
                    ) {
                        catalog.backLenses.forEachIndexed { idx, lens ->
                            LensPill(
                                lens = lens,
                                selected = idx == activeIdx,
                                onClick = { selectBackLens(idx) },
                            )
                        }
                    }
                } else {
                    Spacer(Modifier.height(10.dp))
                }

                Row(
                    Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 24.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Box(Modifier.size(56.dp), contentAlignment = Alignment.Center) {
                        LastShotButton(
                            shot = lastShot,
                            quickShotCount = quickShotCount,
                            onClick = { lastShot?.let(onCaptured) },
                        )
                    }

                    ShutterButton(
                        capturing = capturing,
                        enabled = !capturing && activeLens != null,
                        isRaw = effectiveFormat == CaptureFormat.RawDng,
                        onClick = fireShutter,
                    )

                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        IconButton(
                            onClick = {
                                val next = !showProControls
                                cameraHapticToggle(hapticView, next)
                                showProControls = next
                            },
                            modifier = Modifier
                                .size(40.dp)
                                .clip(CircleShape)
                                .background(if (showProControls) Palette.accent.copy(alpha = 0.25f) else Palette.field.copy(alpha = 0.65f)),
                        ) {
                            Icon(
                                Icons.Default.Tune,
                                tr("Pro controls"),
                                tint = if (showProControls) Palette.accent else Palette.fg,
                                modifier = Modifier.size(20.dp),
                            )
                        }
                        if (catalog.frontLenses.isNotEmpty() && catalog.backLenses.isNotEmpty()) {
                            IconButton(
                                onClick = switchFacing,
                                modifier = Modifier
                                    .size(40.dp)
                                    .clip(CircleShape)
                                    .background(Palette.field.copy(alpha = 0.65f)),
                            ) {
                                Icon(Icons.Default.Cameraswitch, tr("Switch camera"), tint = Palette.fg, modifier = Modifier.size(20.dp))
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun LensPill(
    lens: CameraLens,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val size by animateDpAsState(
        targetValue = if (selected) 44.dp else 38.dp,
        animationSpec = spring(dampingRatio = Spring.DampingRatioMediumBouncy, stiffness = Spring.StiffnessMedium),
        label = "lensPillSize",
    )
    val bg by animateColorAsState(
        targetValue = if (selected) Palette.accent else Color.Black.copy(alpha = 0.55f),
        animationSpec = tween(durationMillis = 160),
        label = "lensPillBg",
    )
    val borderColor by animateColorAsState(
        targetValue = if (selected) Palette.accent else Palette.line,
        animationSpec = tween(durationMillis = 160),
        label = "lensPillBorder",
    )
    Surface(
        shape = CircleShape,
        color = bg,
        border = BorderStroke(1.dp, borderColor),
        modifier = Modifier
            .size(size)
            .clickable(onClick = onClick),
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Text(
                lens.zoomLabel,
                color = if (selected) Palette.bg else Palette.fg,
                fontSize = if (selected) 11.sp else 10.sp,
                fontWeight = FontWeight.SemiBold,
                fontFamily = FontFamily.Monospace,
            )
            if (selected && !lens.supportsRaw) {
                Text(
                    "JPG",
                    color = Palette.bg.copy(alpha = 0.75f),
                    fontSize = 8.sp,
                    fontFamily = FontFamily.Monospace,
                )
            }
        }
    }
}

@Composable
private fun ShutterButton(
    capturing: Boolean,
    enabled: Boolean,
    isRaw: Boolean,
    onClick: () -> Unit,
) {
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .size(72.dp)
            .clip(CircleShape)
            .border(3.dp, Palette.fg, CircleShape)
            .clickable(enabled = enabled, onClick = onClick),
    ) {
        if (capturing) {
            CircularProgressIndicator(
                color = Palette.accent,
                strokeWidth = 3.dp,
                modifier = Modifier.size(50.dp),
            )
        } else {
            Box(
                Modifier
                    .size(58.dp)
                    .clip(CircleShape)
                    .background(if (isRaw) Palette.accent else Palette.fg),
            )
        }
    }
}

@Composable
private fun LastShotButton(
    shot: CapturedPhoto?,
    quickShotCount: Int,
    onClick: () -> Unit,
) {
    if (shot == null) return
    Surface(
        shape = CircleShape,
        color = Palette.field,
        border = BorderStroke(1.dp, Palette.accent),
        modifier = Modifier
            .size(36.dp)
            .clickable(onClick = onClick),
    ) {
        Box(contentAlignment = Alignment.Center) {
            if (quickShotCount > 1) {
                Text(
                    "$quickShotCount",
                    color = Palette.accent,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    fontFamily = FontFamily.Monospace,
                )
            } else {
                Icon(Icons.Default.PhotoLibrary, tr("Open last shot"), tint = Palette.accent, modifier = Modifier.size(18.dp))
            }
        }
    }
}

@Composable
private fun FormatPill(
    activeLens: CameraLens?,
    effectiveFormat: CaptureFormat,
    onClick: () -> Unit,
) {
    val canRaw = activeLens?.supportsRaw == true
    Surface(
        shape = RoundedCornerShape(6.dp),
        color = if (effectiveFormat == CaptureFormat.RawDng) Palette.accent.copy(alpha = 0.22f) else Palette.field.copy(alpha = 0.7f),
        border = BorderStroke(
            1.dp,
            if (effectiveFormat == CaptureFormat.RawDng) Palette.accent else Palette.line,
        ),
        modifier = Modifier
            .padding(horizontal = 4.dp)
            .clickable(enabled = canRaw, onClick = onClick),
    ) {
        Text(
            text = if (effectiveFormat == CaptureFormat.RawDng) "RAW" else "JPG",
            color = if (effectiveFormat == CaptureFormat.RawDng) Palette.accent else Palette.muted,
            fontSize = 10.sp,
            fontWeight = FontWeight.SemiBold,
            fontFamily = FontFamily.Monospace,
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 4.dp),
        )
    }
}

@Composable
private fun FlashButton(flashMode: FlashMode, onClick: () -> Unit) {
    IconButton(onClick = onClick, modifier = Modifier.size(38.dp)) {
        val icon = when (flashMode) {
            FlashMode.Off -> Icons.Default.FlashOff
            FlashMode.Auto -> Icons.Default.FlashAuto
            FlashMode.On -> Icons.Default.FlashOn
        }
        Icon(
            icon,
            tr("Flash"),
            tint = if (flashMode == FlashMode.Off) Palette.muted else Palette.accent,
            modifier = Modifier.size(20.dp),
        )
    }
}

@Composable
private fun GridButton(gridMode: GridMode, onClick: () -> Unit) {
    IconButton(onClick = onClick, modifier = Modifier.size(38.dp)) {
        Icon(
            if (gridMode == GridMode.Off) Icons.Default.GridOff else Icons.Default.GridOn,
            tr("Grid"),
            tint = if (gridMode == GridMode.Off) Palette.muted else Palette.accent,
            modifier = Modifier.size(20.dp),
        )
    }
}

@Composable
private fun LutButton(enabled: Boolean, onClick: () -> Unit) {
    IconButton(onClick = onClick, modifier = Modifier.size(38.dp)) {
        Icon(
            Icons.Default.FilterBAndW,
            tr("Live film preview"),
            tint = if (enabled) Palette.accent else Palette.muted,
            modifier = Modifier.size(20.dp),
        )
    }
}

@Composable
private fun CameraOptionsButton(
    editor: Editor,
    expanded: Boolean,
    onExpandedChange: (Boolean) -> Unit,
) {
    Box {
        IconButton(onClick = { onExpandedChange(true) }, modifier = Modifier.size(38.dp)) {
            Icon(Icons.Default.MoreVert, tr("More"), tint = Palette.fg, modifier = Modifier.size(20.dp))
        }
        DropdownMenu(expanded = expanded, onDismissRequest = { onExpandedChange(false) }) {
            DropdownMenuItem(
                text = {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(checked = editor.cameraSaveToGallery, onCheckedChange = null)
                        Spacer(Modifier.width(8.dp))
                        Text(tr("Save originals to DCIM/Negs"))
                    }
                },
                onClick = { editor.chooseCameraSaveToGallery(!editor.cameraSaveToGallery) },
            )
            DropdownMenuItem(
                text = {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(checked = editor.cameraQuickShoot, onCheckedChange = null)
                        Spacer(Modifier.width(8.dp))
                        Text(tr("Quick shoot (stay in camera)"))
                    }
                },
                onClick = { editor.chooseCameraQuickShoot(!editor.cameraQuickShoot) },
            )
        }
    }
}

@Composable
private fun StatusBanner(text: String, isError: Boolean, modifier: Modifier) {
    Surface(
        color = if (isError) Palette.danger.copy(alpha = 0.9f) else Palette.panel.copy(alpha = 0.92f),
        shape = RoundedCornerShape(8.dp),
        modifier = modifier,
    ) {
        Text(
            text,
            color = if (isError) Color.White else Palette.fg,
            fontSize = 12.sp,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
        )
    }
}

@Composable
private fun FilmStrip(
    films: List<Stock>,
    selectedId: String,
    onSelect: (String) -> Unit,
) {
    val hapticView = LocalView.current
    Row(
        Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 12.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        films.forEach { stock ->
            val selected = stock.id == selectedId
            Surface(
                shape = RoundedCornerShape(14.dp),
                color = if (selected) Palette.accent else Palette.field.copy(alpha = 0.75f),
                modifier = Modifier.clickable {
                    if (!selected) cameraHapticTick(hapticView)
                    onSelect(stock.id)
                },
            ) {
                Text(
                    text = stock.name,
                    color = if (selected) Palette.bg else Palette.fg,
                    fontSize = 11.sp,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                )
            }
        }
    }
}

@Composable
private fun ProControlsPanel(
    lens: CameraLens,
    exposure: ExposureSettings,
    focusPeaking: Boolean,
    onToggleFocusPeaking: () -> Unit,
    onChange: (ExposureSettings) -> Unit,
) {
    val maxShutterNs = ExposureMath.effectiveMaxShutterNs(lens.maxExposureNs, lens.minExposureNs)
    Column(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 6.dp),
    ) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(bottom = 4.dp),
        ) {
            ModeChip(label = "AE", selected = !exposure.manual) {
                onChange(exposure.copy(manual = false))
            }
            ModeChip(label = "M", selected = exposure.manual) {
                onChange(exposure.copy(manual = true))
            }
            if (lens.minFocusDistance > 0f) {
                Spacer(Modifier.width(8.dp))
                ModeChip(label = "AF", selected = !exposure.manualFocus) {
                    onChange(exposure.copy(manualFocus = false))
                }
                ModeChip(label = "MF", selected = exposure.manualFocus) {
                    onChange(exposure.copy(manualFocus = true))
                }
                if (exposure.manualFocus) {
                    ModeChip(label = "PEAK", selected = focusPeaking, onClick = onToggleFocusPeaking)
                }
            }
            if (exposure.manual) {
                Spacer(Modifier.weight(1f))
                Text(
                    "max ${ExposureMath.formatShutter(maxShutterNs)}",
                    color = Palette.faint,
                    fontSize = 10.sp,
                    fontFamily = FontFamily.Monospace,
                )
            }
        }

        val colors = SliderDefaults.colors(
            thumbColor = Palette.accent,
            activeTrackColor = Palette.accent,
            inactiveTrackColor = Palette.line,
        )

        if (!exposure.manual) {
            val ev = exposure.evSteps * lens.aeCompStep
            LabeledSlider(
                label = "EV",
                valueText = ExposureMath.formatEv(ev),
                value = exposure.evSteps.toFloat(),
                range = lens.aeCompMin.toFloat()..lens.aeCompMax.toFloat(),
                detent = 0f,
                colors = colors,
                onValueChange = { onChange(exposure.copy(evSteps = it.roundToInt())) },
            )
        } else {
            val isoT = ExposureMath.isoToSlider(exposure.iso, lens.minIso, lens.maxIso)
            LabeledSlider(
                label = "ISO",
                valueText = "${exposure.iso}",
                value = isoT,
                range = 0f..1f,
                detent = null,
                colors = colors,
                onValueChange = {
                    onChange(exposure.copy(iso = ExposureMath.sliderToIso(it, lens.minIso, lens.maxIso)))
                },
            )
            val shutterT = ExposureMath.shutterToSlider(exposure.shutterNs, lens.minExposureNs, lens.maxExposureNs)
            LabeledSlider(
                label = "SS",
                valueText = ExposureMath.formatShutter(exposure.shutterNs),
                value = shutterT,
                range = 0f..1f,
                detent = null,
                colors = colors,
                onValueChange = {
                    onChange(exposure.copy(shutterNs = ExposureMath.sliderToShutter(it, lens.minExposureNs, lens.maxExposureNs)))
                },
            )
        }

        if (exposure.manualFocus && lens.minFocusDistance > 0f) {
            LabeledSlider(
                label = "MF",
                valueText = ExposureMath.formatFocusDistance(exposure.focusDistance),
                value = exposure.focusDistance,
                range = 0f..lens.minFocusDistance,
                detent = 0f,
                colors = colors,
                onValueChange = { onChange(exposure.copy(focusDistance = it)) },
            )
        }
    }
}

@Composable
private fun ModeChip(label: String, selected: Boolean, onClick: () -> Unit) {
    val hapticView = LocalView.current
    Surface(
        shape = RoundedCornerShape(6.dp),
        color = if (selected) Palette.accent else Palette.field,
        modifier = Modifier.clickable {
            cameraHapticTick(hapticView)
            onClick()
        },
    ) {
        Text(
            text = label,
            color = if (selected) Palette.bg else Palette.muted,
            fontSize = 11.sp,
            fontWeight = FontWeight.SemiBold,
            fontFamily = FontFamily.Monospace,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
        )
    }
}

@Composable
private fun LabeledSlider(
    label: String,
    valueText: String,
    value: Float,
    range: ClosedFloatingPointRange<Float>,
    detent: Float?,
    colors: androidx.compose.material3.SliderColors,
    onValueChange: (Float) -> Unit,
) {
    val hapticView = LocalView.current
    val span = (range.endInclusive - range.start).coerceAtLeast(1e-4f)
    val bucketSize = span / 24f
    var lastBucket by remember { mutableStateOf<Int?>(null) }
    var lastValue by remember { mutableStateOf<Float?>(null) }
    var lastTickMs by remember { mutableStateOf(0L) }
    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().height(34.dp)) {
        Text(
            label,
            color = Palette.muted,
            fontSize = 11.sp,
            fontFamily = FontFamily.Monospace,
            modifier = Modifier.width(34.dp),
        )
        Slider(
            value = value.coerceIn(range.start, range.endInclusive),
            onValueChange = { raw ->
                val clamped = raw.coerceIn(range.start, range.endInclusive)
                val now = SystemClock.uptimeMillis()
                val prev = lastValue
                val nextBucket = ((clamped - range.start) / bucketSize).roundToInt()
                if (prev != null) {
                    val hitEdge = (clamped <= range.start + 1e-4f && prev > range.start + span * 0.02f) ||
                        (clamped >= range.endInclusive - 1e-4f && prev < range.endInclusive - span * 0.02f)
                    val hitDetent = detent != null && (
                        (kotlin.math.abs(clamped - detent) <= span * 0.015f && kotlin.math.abs(prev - detent) > span * 0.015f) ||
                            (prev < detent && clamped > detent) ||
                            (prev > detent && clamped < detent)
                        )
                    if (hitEdge || hitDetent) {
                        cameraHapticDetent(hapticView)
                        lastTickMs = now
                    } else if (nextBucket != lastBucket && now - lastTickMs >= 28L) {
                        cameraHapticStepTick(hapticView)
                        lastTickMs = now
                    }
                }
                lastValue = clamped
                lastBucket = nextBucket
                onValueChange(clamped)
            },
            onValueChangeFinished = {
                lastValue = null
                lastBucket = null
            },
            valueRange = range,
            colors = colors,
            modifier = Modifier.weight(1f),
        )
        Text(
            valueText,
            color = Palette.fg,
            fontSize = 11.sp,
            fontFamily = FontFamily.Monospace,
            modifier = Modifier.width(64.dp),
        )
    }
}

private fun cameraHapticTick(view: View) {
    view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
}

private fun cameraHapticStepTick(view: View) {
    view.performHapticFeedback(
        if (Build.VERSION.SDK_INT >= 34) HapticFeedbackConstants.SEGMENT_FREQUENT_TICK
        else HapticFeedbackConstants.CLOCK_TICK,
    )
}

private fun cameraHapticDetent(view: View) {
    view.performHapticFeedback(
        if (Build.VERSION.SDK_INT >= 34) HapticFeedbackConstants.SEGMENT_TICK
        else HapticFeedbackConstants.CONTEXT_CLICK,
    )
}

private fun cameraHapticToggle(view: View, on: Boolean) {
    view.performHapticFeedback(
        if (Build.VERSION.SDK_INT >= 34) {
            if (on) HapticFeedbackConstants.TOGGLE_ON else HapticFeedbackConstants.TOGGLE_OFF
        } else {
            HapticFeedbackConstants.CLOCK_TICK
        },
    )
}

private fun cameraHapticConfirm(view: View) {
    view.performHapticFeedback(
        if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM
        else HapticFeedbackConstants.CONTEXT_CLICK,
    )
}

private fun cameraHapticReject(view: View) {
    view.performHapticFeedback(
        if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.REJECT
        else HapticFeedbackConstants.LONG_PRESS,
    )
}

@Composable
private fun GridOverlay(mode: GridMode, modifier: Modifier) {
    Canvas(modifier) {
        val color = Color.White.copy(alpha = 0.28f)
        val stroke = 1.dp.toPx()
        val f1 = if (mode == GridMode.Golden) 0.382f else 1f / 3f
        val f2 = if (mode == GridMode.Golden) 0.618f else 2f / 3f
        drawLine(color, Offset(size.width * f1, 0f), Offset(size.width * f1, size.height), stroke)
        drawLine(color, Offset(size.width * f2, 0f), Offset(size.width * f2, size.height), stroke)
        drawLine(color, Offset(0f, size.height * f1), Offset(size.width, size.height * f1), stroke)
        drawLine(color, Offset(0f, size.height * f2), Offset(size.width, size.height * f2), stroke)
    }
}
