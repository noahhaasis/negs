package dev.negs.app

import android.annotation.SuppressLint
import android.content.ContentValues
import android.content.Context
import android.graphics.ImageFormat
import android.graphics.Rect
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CameraMetadata
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.CaptureResult
import android.hardware.camera2.DngCreator
import android.hardware.camera2.TotalCaptureResult
import android.hardware.camera2.params.MeteringRectangle
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.Image
import android.media.ImageReader
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.provider.MediaStore
import android.util.Log
import android.util.Size
import android.view.OrientationEventListener
import android.view.Surface
import android.view.WindowManager
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** Captured photograph saved straight from Camera2 (native RAW DNG or JPEG). */
data class CapturedPhoto(
    val file: File,
    val name: String,
    val isRaw: Boolean,
    val savedToGallery: Boolean,
)

private data class OpenAttempt(
    val mode: LensOpenMode,
    val cameraId: String,
    val physicalId: String?,
    val zoomRatio: Float?,
)

private class PendingStill(
    val format: CaptureFormat,
    val characteristics: CameraCharacteristics,
    val deviceDegrees: Int,
    val frontFacing: Boolean,
    val saveToGallery: Boolean,
    val onSaved: (CapturedPhoto) -> Unit,
    val onError: (String) -> Unit,
) {
    var image: Image? = null
    var result: TotalCaptureResult? = null
    val finished = AtomicBoolean(false)
}

/**
 * Full native Camera2 hardware controller with:
 * - Multi-lens discovery and 3-tier resilient open (DirectPhysical -> LogicalPhysicalStream -> LogicalZoomRatio)
 * - Separate high-resolution `RAW_SENSOR` (`DngCreator`) and `JPEG` `ImageReader` pipelines
 * - Zero-copy preview surface output (never screenshots the viewfinder)
 * - Manual ISO / shutter / focus, EV compensation, tap-to-focus/meter, OIS, flash/torch
 * - Exact sensor-timestamp pairing between `Image` and `TotalCaptureResult`
 * - Zero-permission MediaStore export to `DCIM/Negs` on Android 10+
 */
class Camera2Controller(private val context: Context) {

    private val manager = context.getSystemService(Context.CAMERA_SERVICE) as CameraManager
    private var thread: HandlerThread? = null
    private var handler: Handler? = null
    private var executor: Executor? = null

    private var cameraDevice: CameraDevice? = null
    private var captureSession: CameraCaptureSession? = null
    private var imageReader: ImageReader? = null
    private var previewSurface: Surface? = null
    private var previewSurfaceTexture: SurfaceTexture? = null
    private var previewBuilder: CaptureRequest.Builder? = null

    private var activeAttempt: OpenAttempt? = null
    private var activeChars: CameraCharacteristics? = null
    private var sensorCharsForDng: CameraCharacteristics? = null
    private var activeLens: CameraLens? = null
    private var activeFormat: CaptureFormat = CaptureFormat.RawDng
    private var pendingAttempts: ArrayDeque<OpenAttempt> = ArrayDeque()
    private var lastTelemetryMs = 0L

    private var deviceDegrees = 0
    private var orientationListener: OrientationEventListener? = null

    // Pending still capture tracking paired by SENSOR_TIMESTAMP (with single-flight fallback).
    private var activeStill: PendingStill? = null
    private val pendingImages = ConcurrentHashMap<Long, Image>()
    private val pendingResults = ConcurrentHashMap<Long, TotalCaptureResult>()
    private var focusResetRunnable: Runnable? = null
    private var captureTimeoutRunnable: Runnable? = null
    private var waitingForPrecapture = false
    private var precaptureStartedMs = 0L

    private val _catalog = MutableStateFlow(LensCatalog(emptyList(), emptyList(), 0))
    val catalog: StateFlow<LensCatalog> = _catalog

    private val _telemetry = MutableStateFlow(LiveTelemetry())
    val telemetry: StateFlow<LiveTelemetry> = _telemetry

    private val _previewGeometry = MutableStateFlow(Triple(1440, 1080, 90))
    val previewGeometry: StateFlow<Triple<Int, Int, Int>> = _previewGeometry

    private val _capturing = MutableStateFlow(false)
    val capturing: StateFlow<Boolean> = _capturing

    private val _error = MutableStateFlow<String?>(null)
    val error: StateFlow<String?> = _error

    @Volatile
    private var exposure = ExposureSettings()

    @Volatile
    private var flashMode = FlashMode.Off

    @Volatile
    private var previewRunning = false

    fun start() {
        if (thread != null) return
        val t = HandlerThread("NegsCamera2").apply { start() }
        val h = Handler(t.looper)
        thread = t
        handler = h
        executor = Executor { r -> h.post(r) }
        previewRunning = true

        _catalog.value = CameraLensDiscovery.discover(manager)

        orientationListener = object : OrientationEventListener(context) {
            override fun onOrientationChanged(orientation: Int) {
                if (orientation == ORIENTATION_UNKNOWN) return
                deviceDegrees = ((orientation + 45) / 90 * 90) % 360
            }
        }.also { if (it.canDetectOrientation()) it.enable() }
    }

    /**
     * Pauses the Camera2 hardware session on lock/background while keeping the valid
     * `previewSurface`/`previewSurfaceTexture` reference (GLSurfaceView preserves its
     * EGL context on pause, so `onSurfaceCreated` won't fire again on resume).
     */
    fun pauseCamera() {
        previewRunning = false
        orientationListener?.disable()
        val h = handler ?: return
        h.post {
            closeCameraLocked()
        }
    }

    /**
     * Resumes Camera2 after lock/background: re-enables orientation tracking, ensures the
     * surface pair is attached if still valid, and re-opens the active lens.
     */
    fun resumeCamera(
        lens: CameraLens?,
        preferredFormat: CaptureFormat,
        surfacePair: Pair<Surface, SurfaceTexture>?,
    ) {
        if (thread == null) start()
        previewRunning = true
        orientationListener?.let { if (it.canDetectOrientation()) it.enable() }
        val h = handler ?: return
        h.post {
            if (surfacePair != null && surfacePair.first.isValid) {
                previewSurface = surfacePair.first
                previewSurfaceTexture = surfacePair.second
            }
            val target = lens ?: activeLens ?: return@post
            val effectiveFormat = if (preferredFormat == CaptureFormat.RawDng && target.supportsRaw) {
                CaptureFormat.RawDng
            } else {
                CaptureFormat.Jpeg
            }
            _error.value = null
            activeLens = target
            activeFormat = effectiveFormat
            pendingAttempts = ArrayDeque(buildAttempts(target))
            closeCameraLocked()
            openNextAttemptLocked()
        }
    }

    fun attachPreviewSurface(surface: Surface, surfaceTexture: SurfaceTexture) {
        val h = handler ?: return
        h.post {
            previewSurface = surface
            previewSurfaceTexture = surfaceTexture
            if (!previewRunning) return@post
            val lens = activeLens
            if (lens != null && cameraDevice != null) {
                createSessionLocked()
            } else if (lens != null) {
                openNextAttemptLocked()
            }
        }
    }

    fun detachPreviewSurface() {
        val h = handler ?: return
        h.post {
            closeCameraLocked()
            previewSurface = null
            previewSurfaceTexture = null
        }
    }

    fun openLens(lens: CameraLens, preferredFormat: CaptureFormat) {
        val h = handler ?: return
        h.post {
            _error.value = null
            val effectiveFormat = if (preferredFormat == CaptureFormat.RawDng && lens.supportsRaw) {
                CaptureFormat.RawDng
            } else {
                CaptureFormat.Jpeg
            }
            activeLens = lens
            activeFormat = effectiveFormat
            pendingAttempts = ArrayDeque(buildAttempts(lens))
            closeCameraLocked()
            openNextAttemptLocked()
        }
    }

    fun updateExposure(next: ExposureSettings) {
        exposure = next
        val h = handler ?: return
        h.post { applyPreviewRequestLocked() }
    }

    fun updateFlash(mode: FlashMode) {
        flashMode = mode
        val h = handler ?: return
        h.post { applyPreviewRequestLocked() }
    }

    fun clearError() {
        _error.value = null
    }

    fun triggerFocusAndMeter(normX: Float, normY: Float) {
        val h = handler ?: return
        h.post {
            val session = captureSession ?: return@post
            val builder = previewBuilder ?: return@post
            val chars = sensorCharsForDng ?: activeChars ?: return@post
            val activeArray = chars.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE) ?: return@post
            val lens = activeLens ?: return@post
            val coords = ExposureMath.mapTapToMeteringRect(
                normX = normX,
                normY = normY,
                activeWidth = activeArray.width(),
                activeHeight = activeArray.height(),
                sensorOrientation = lens.sensorOrientation,
                frontFacing = lens.facing == LensFacing.Front,
                displayRotationDeg = currentDisplayRotationDegrees(),
            )
            val rect = Rect(
                activeArray.left + coords[0],
                activeArray.top + coords[1],
                activeArray.left + coords[2],
                activeArray.top + coords[3],
            )
            val metering = arrayOf(MeteringRectangle(rect, MeteringRectangle.METERING_WEIGHT_MAX))
            try {
                if ((chars.get(CameraCharacteristics.CONTROL_MAX_REGIONS_AF) ?: 0) > 0) {
                    builder.set(CaptureRequest.CONTROL_AF_REGIONS, metering)
                }
                if ((chars.get(CameraCharacteristics.CONTROL_MAX_REGIONS_AE) ?: 0) > 0 && !exposure.manual) {
                    builder.set(CaptureRequest.CONTROL_AE_REGIONS, metering)
                }
                if (!exposure.manualFocus && lens.minFocusDistance > 0f) {
                    builder.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_AUTO)
                    builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_START)
                    session.capture(builder.build(), previewCallback, h)
                    builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_IDLE)
                }
                session.setRepeatingRequest(builder.build(), previewCallback, h)
                focusResetRunnable?.let { h.removeCallbacks(it) }
                focusResetRunnable = Runnable {
                    if (!exposure.manualFocus && captureSession != null) {
                        builder.set(CaptureRequest.CONTROL_AF_REGIONS, null)
                        builder.set(CaptureRequest.CONTROL_AE_REGIONS, null)
                        applyPreviewRequestLocked()
                    }
                }.also { h.postDelayed(it, 3500L) }
            } catch (e: Exception) {
                Log.w(TAG, "tap-to-focus failed: ${e.message}")
            }
        }
    }

    fun capture(
        saveToGallery: Boolean,
        onSaved: (CapturedPhoto) -> Unit,
        onError: (String) -> Unit,
    ) {
        val h = handler ?: return
        h.post {
            if (_capturing.value) return@post
            val device = cameraDevice
            val session = captureSession
            val lens = activeLens
            val chars = sensorCharsForDng ?: activeChars
            if (device == null || session == null || lens == null || chars == null) {
                onError(tr("The camera isn’t ready yet."))
                return@post
            }
            _capturing.value = true
            pendingImages.clear()
            pendingResults.clear()
            activeStill = PendingStill(
                format = activeFormat,
                characteristics = chars,
                deviceDegrees = deviceDegrees,
                frontFacing = lens.facing == LensFacing.Front,
                saveToGallery = saveToGallery,
                onSaved = onSaved,
                onError = onError,
            )

            // Safety timeout so dark scenes or strict vendor AE states never stall the shutter.
            captureTimeoutRunnable?.let { h.removeCallbacks(it) }
            val timeoutMs = if (exposure.manual) {
                max(8_000L, (exposure.shutterNs / 1_000_000L) + 6_000L)
            } else {
                6_000L
            }
            captureTimeoutRunnable = Runnable {
                if (waitingForPrecapture) {
                    waitingForPrecapture = false
                    fireStillCaptureLocked()
                } else if (_capturing.value) {
                    finishStillError("Timed out waiting for camera frame.")
                }
            }.also { h.postDelayed(it, timeoutMs) }

            val needsPrecapture = !exposure.manual &&
                flashMode != FlashMode.Off &&
                lens.hasFlash
            if (needsPrecapture) {
                waitingForPrecapture = true
                precaptureStartedMs = SystemClock.elapsedRealtime()
                try {
                    val builder = previewBuilder
                    if (builder != null) {
                        builder.set(CaptureRequest.CONTROL_AE_PRECAPTURE_TRIGGER, CaptureRequest.CONTROL_AE_PRECAPTURE_TRIGGER_START)
                        session.capture(builder.build(), previewCallback, h)
                        builder.set(CaptureRequest.CONTROL_AE_PRECAPTURE_TRIGGER, CaptureRequest.CONTROL_AE_PRECAPTURE_TRIGGER_IDLE)
                    } else {
                        waitingForPrecapture = false
                        fireStillCaptureLocked()
                    }
                } catch (_: Exception) {
                    waitingForPrecapture = false
                    fireStillCaptureLocked()
                }
            } else {
                fireStillCaptureLocked()
            }
        }
    }

    fun stop() {
        previewRunning = false
        orientationListener?.disable()
        orientationListener = null
        val h = handler
        val t = thread
        if (h != null) {
            h.post {
                focusResetRunnable?.let { h.removeCallbacks(it) }
                captureTimeoutRunnable?.let { h.removeCallbacks(it) }
                closeCameraLocked()
                previewSurface = null
                previewSurfaceTexture = null
                t?.quitSafely()
            }
        }
        thread = null
        handler = null
        executor = null
    }

    fun currentDisplayRotationDegrees(): Int {
        val wm = context.getSystemService(Context.WINDOW_SERVICE) as WindowManager
        @Suppress("DEPRECATION")
        return when (wm.defaultDisplay.rotation) {
            Surface.ROTATION_90 -> 90
            Surface.ROTATION_180 -> 180
            Surface.ROTATION_270 -> 270
            else -> 0
        }
    }

    private fun buildAttempts(lens: CameraLens): List<OpenAttempt> {
        val list = mutableListOf<OpenAttempt>()
        when (lens.openMode) {
            LensOpenMode.DirectPhysical -> {
                list += OpenAttempt(LensOpenMode.DirectPhysical, lens.openCameraId, null, null)
                if (lens.fallbackLogicalId != null && lens.fallbackPhysicalId != null) {
                    list += OpenAttempt(LensOpenMode.LogicalPhysicalStream, lens.fallbackLogicalId, lens.fallbackPhysicalId, null)
                }
                if (lens.fallbackLogicalId != null && lens.fallbackZoomRatio != null) {
                    list += OpenAttempt(LensOpenMode.LogicalZoomRatio, lens.fallbackLogicalId, null, lens.fallbackZoomRatio)
                }
            }
            LensOpenMode.LogicalPhysicalStream -> {
                if (lens.physicalCameraId != null) {
                    list += OpenAttempt(LensOpenMode.LogicalPhysicalStream, lens.openCameraId, lens.physicalCameraId, null)
                }
                if (lens.fallbackLogicalId != null && lens.fallbackZoomRatio != null) {
                    list += OpenAttempt(LensOpenMode.LogicalZoomRatio, lens.fallbackLogicalId, null, lens.fallbackZoomRatio)
                }
            }
            LensOpenMode.LogicalZoomRatio -> {
                list += OpenAttempt(LensOpenMode.LogicalZoomRatio, lens.openCameraId, null, lens.fallbackZoomRatio ?: 1f)
            }
        }
        return list.distinct()
    }

    @SuppressLint("MissingPermission")
    private fun openNextAttemptLocked() {
        if (!previewRunning) return
        val attempt = pendingAttempts.removeFirstOrNull()
        if (attempt == null) {
            _error.value = tr("Couldn’t open this camera lens.")
            return
        }
        activeAttempt = attempt
        try {
            activeChars = manager.getCameraCharacteristics(attempt.cameraId)
            sensorCharsForDng = if (attempt.physicalId != null) {
                try {
                    manager.getCameraCharacteristics(attempt.physicalId)
                } catch (_: Exception) {
                    activeChars
                }
            } else {
                activeChars
            }
            Log.i(TAG, "Opening lens ${activeLens?.zoomLabel} via ${attempt.mode} (${attempt.cameraId}/${attempt.physicalId ?: "-"} zoom=${attempt.zoomRatio ?: "-"})")
            manager.openCamera(attempt.cameraId, stateCallback, handler)
        } catch (e: SecurityException) {
            _error.value = tr("Camera permission is needed to take photos.")
        } catch (e: Exception) {
            Log.w(TAG, "Attempt ${attempt.mode} failed immediately: ${e.message}")
            openNextAttemptLocked()
        }
    }

    private val stateCallback = object : CameraDevice.StateCallback() {
        override fun onOpened(camera: CameraDevice) {
            if (!previewRunning) {
                camera.close()
                return
            }
            cameraDevice = camera
            if (previewSurface != null) {
                createSessionLocked()
            }
        }

        override fun onDisconnected(camera: CameraDevice) {
            camera.close()
            if (cameraDevice === camera) cameraDevice = null
        }

        override fun onError(camera: CameraDevice, errorCode: Int) {
            Log.w(TAG, "CameraDevice error $errorCode on ${activeAttempt?.mode} ${activeAttempt?.cameraId}")
            camera.close()
            if (cameraDevice === camera) cameraDevice = null
            if (pendingAttempts.isNotEmpty() && previewRunning) {
                openNextAttemptLocked()
            } else {
                _error.value = tr("Couldn’t open this camera lens.")
            }
        }
    }

    private fun createSessionLocked() {
        val device = cameraDevice ?: return
        val attempt = activeAttempt ?: return
        val preview = previewSurface ?: return
        val chars = sensorCharsForDng ?: activeChars ?: return
        val map = chars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
            ?: activeChars?.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
            ?: run {
                openNextAttemptLocked()
                return
            }

        // Choose largest capture size for the selected format (falling back to JPEG if needed).
        var chosenFormat = activeFormat
        val rawSizes = if (chosenFormat == CaptureFormat.RawDng) {
            map.getOutputSizes(ImageFormat.RAW_SENSOR).orEmpty()
        } else {
            emptyArray()
        }
        val captureSize: Size
        val readerFormat: Int
        if (chosenFormat == CaptureFormat.RawDng && rawSizes.isNotEmpty()) {
            captureSize = rawSizes.maxByOrNull { it.width.toLong() * it.height.toLong() }!!
            readerFormat = ImageFormat.RAW_SENSOR
        } else {
            chosenFormat = CaptureFormat.Jpeg
            activeFormat = CaptureFormat.Jpeg
            val jpegSizes = map.getOutputSizes(ImageFormat.JPEG).orEmpty()
            captureSize = jpegSizes.maxByOrNull { it.width.toLong() * it.height.toLong() }
                ?: Size(1920, 1080)
            readerFormat = ImageFormat.JPEG
        }

        val targetAspect = captureSize.width.toFloat() / max(captureSize.height, 1).toFloat()
        val previewSizes: Array<out Size> = map.getOutputSizes(SurfaceTexture::class.java).orEmpty()
        val previewSize = choosePreviewSize(previewSizes, targetAspect)
        previewSurfaceTexture?.setDefaultBufferSize(previewSize.width, previewSize.height)

        val orientation = chars.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: activeLens?.sensorOrientation ?: 90
        _previewGeometry.value = Triple(previewSize.width, previewSize.height, orientation)

        imageReader?.close()
        val reader = ImageReader.newInstance(captureSize.width, captureSize.height, readerFormat, 3)
        reader.setOnImageAvailableListener(onImageAvailable, handler)
        imageReader = reader

        val previewConfig = OutputConfiguration(preview)
        val captureConfig = OutputConfiguration(reader.surface)
        if (attempt.mode == LensOpenMode.LogicalPhysicalStream && attempt.physicalId != null) {
            previewConfig.setPhysicalCameraId(attempt.physicalId)
            captureConfig.setPhysicalCameraId(attempt.physicalId)
        }

        val exec = executor ?: return
        val sessionConfig = SessionConfiguration(
            SessionConfiguration.SESSION_REGULAR,
            listOf(previewConfig, captureConfig),
            exec,
            object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) {
                    if (cameraDevice !== device || !previewRunning) {
                        session.close()
                        return
                    }
                    captureSession = session
                    try {
                        previewBuilder = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                            addTarget(preview)
                        }
                        applyPreviewRequestLocked()
                    } catch (e: Exception) {
                        Log.w(TAG, "Preview request failed: ${e.message}")
                        fallbackAfterSessionFailureLocked()
                    }
                }

                override fun onConfigureFailed(session: CameraCaptureSession) {
                    Log.w(TAG, "Session configure failed for ${attempt.mode} (${attempt.cameraId}/${attempt.physicalId})")
                    fallbackAfterSessionFailureLocked()
                }
            },
        )
        try {
            device.createCaptureSession(sessionConfig)
        } catch (e: Exception) {
            Log.w(TAG, "createCaptureSession threw: ${e.message}")
            fallbackAfterSessionFailureLocked()
        }
    }

    private fun fallbackAfterSessionFailureLocked() {
        closeCameraLocked()
        if (pendingAttempts.isNotEmpty() && previewRunning) {
            openNextAttemptLocked()
        } else {
            _error.value = tr("Couldn’t start the camera preview.")
        }
    }

    private fun applyPreviewRequestLocked() {
        val session = captureSession ?: return
        val builder = previewBuilder ?: return
        val h = handler ?: return
        val lens = activeLens ?: return
        val chars = sensorCharsForDng ?: activeChars ?: return

        applyCommonControls(builder, chars, lens, isStill = false)
        try {
            session.setRepeatingRequest(builder.build(), previewCallback, h)
        } catch (e: Exception) {
            Log.w(TAG, "setRepeatingRequest failed: ${e.message}")
        }
    }

    private fun applyCommonControls(
        builder: CaptureRequest.Builder,
        chars: CameraCharacteristics,
        lens: CameraLens,
        isStill: Boolean,
    ) {
        val attempt = activeAttempt
        if (attempt?.mode == LensOpenMode.LogicalZoomRatio && attempt.zoomRatio != null) {
            applyZoom(builder, activeChars ?: chars, attempt.zoomRatio)
        }

        // OIS when supported by the lens.
        val oisModes = chars.get(CameraCharacteristics.LENS_INFO_AVAILABLE_OPTICAL_STABILIZATION)
        if (oisModes != null && CameraMetadata.LENS_OPTICAL_STABILIZATION_MODE_ON in oisModes) {
            builder.set(CaptureRequest.LENS_OPTICAL_STABILIZATION_MODE, CaptureRequest.LENS_OPTICAL_STABILIZATION_MODE_ON)
        }

        // Exposure: Manual ISO/shutter or Auto AE + EV bias + Flash.
        val exp = exposure
        if (exp.manual) {
            builder.set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO)
            builder.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_OFF)
            builder.set(CaptureRequest.CONTROL_AE_EXPOSURE_COMPENSATION, 0)
            builder.set(CaptureRequest.SENSOR_SENSITIVITY, exp.iso.coerceIn(lens.minIso, lens.maxIso))
            builder.set(
                CaptureRequest.SENSOR_EXPOSURE_TIME,
                exp.shutterNs.coerceIn(lens.minExposureNs, lens.maxExposureNs),
            )
            builder.set(CaptureRequest.FLASH_MODE, CaptureRequest.FLASH_MODE_OFF)
        } else {
            val aeMode = when {
                !lens.hasFlash || flashMode == FlashMode.Off -> CaptureRequest.CONTROL_AE_MODE_ON
                flashMode == FlashMode.Auto -> CaptureRequest.CONTROL_AE_MODE_ON_AUTO_FLASH
                else -> CaptureRequest.CONTROL_AE_MODE_ON_ALWAYS_FLASH
            }
            val availAe = chars.get(CameraCharacteristics.CONTROL_AE_AVAILABLE_MODES) ?: IntArray(0)
            builder.set(
                CaptureRequest.CONTROL_AE_MODE,
                if (aeMode in availAe) aeMode else CaptureRequest.CONTROL_AE_MODE_ON,
            )
            builder.set(
                CaptureRequest.CONTROL_AE_EXPOSURE_COMPENSATION,
                exp.evSteps.coerceIn(lens.aeCompMin, lens.aeCompMax),
            )
            builder.set(CaptureRequest.FLASH_MODE, CaptureRequest.FLASH_MODE_OFF)
        }

        // Focus: Manual diopters or Continuous Picture AF.
        if (exp.manualFocus && lens.minFocusDistance > 0f) {
            builder.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_OFF)
            builder.set(CaptureRequest.LENS_FOCUS_DISTANCE, exp.focusDistance.coerceIn(0f, lens.minFocusDistance))
        } else if (lens.minFocusDistance > 0f) {
            val availAf = chars.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES) ?: IntArray(0)
            val afMode = if (isStill) {
                CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE
            } else {
                CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE
            }
            if (afMode in availAf) {
                builder.set(CaptureRequest.CONTROL_AF_MODE, afMode)
            }
        }
    }

    private fun applyZoom(builder: CaptureRequest.Builder, chars: CameraCharacteristics, zoom: Float) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val range = chars.get(CameraCharacteristics.CONTROL_ZOOM_RATIO_RANGE)
            val clamped = if (range != null) zoom.coerceIn(range.lower, range.upper) else zoom.coerceAtLeast(1f)
            builder.set(CaptureRequest.CONTROL_ZOOM_RATIO, clamped)
        } else {
            val active = chars.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE) ?: return
            val clamped = max(1f, zoom)
            val cropW = (active.width() / clamped).roundToInt().coerceAtLeast(16)
            val cropH = (active.height() / clamped).roundToInt().coerceAtLeast(16)
            val left = active.left + (active.width() - cropW) / 2
            val top = active.top + (active.height() - cropH) / 2
            builder.set(CaptureRequest.SCALER_CROP_REGION, Rect(left, top, left + cropW, top + cropH))
        }
    }

    private fun fireStillCaptureLocked() {
        val device = cameraDevice ?: run {
            finishStillError(tr("The camera isn’t ready yet."))
            return
        }
        val session = captureSession ?: run {
            finishStillError(tr("The camera isn’t ready yet."))
            return
        }
        val reader = imageReader ?: run {
            finishStillError(tr("The camera isn’t ready yet."))
            return
        }
        val lens = activeLens ?: return
        val chars = sensorCharsForDng ?: activeChars ?: return
        val h = handler ?: return

        try {
            val builder = device.createCaptureRequest(CameraDevice.TEMPLATE_STILL_CAPTURE).apply {
                addTarget(reader.surface)
                applyCommonControls(this, chars, lens, isStill = true)
                val orientation = ExposureMath.computeJpegOrientation(
                    lens.sensorOrientation,
                    deviceDegrees,
                    lens.facing == LensFacing.Front,
                )
                set(CaptureRequest.JPEG_ORIENTATION, orientation)
                set(CaptureRequest.JPEG_QUALITY, 98.toByte())
            }
            session.capture(builder.build(), stillCallback, h)
        } catch (e: Exception) {
            finishStillError(e.message ?: "Capture failed")
        }
    }

    private val previewCallback = object : CameraCaptureSession.CaptureCallback() {
        override fun onCaptureCompleted(
            session: CameraCaptureSession,
            request: CaptureRequest,
            result: TotalCaptureResult,
        ) {
            val now = SystemClock.elapsedRealtime()
            if (waitingForPrecapture) {
                val aeState = result.get(CaptureResult.CONTROL_AE_STATE)
                val converged = aeState == null ||
                    aeState == CaptureResult.CONTROL_AE_STATE_CONVERGED ||
                    aeState == CaptureResult.CONTROL_AE_STATE_FLASH_REQUIRED ||
                    aeState == CaptureResult.CONTROL_AE_STATE_LOCKED
                if (converged || now - precaptureStartedMs > 1200L) {
                    waitingForPrecapture = false
                    fireStillCaptureLocked()
                }
            }
            if (now - lastTelemetryMs >= 120L) {
                lastTelemetryMs = now
                val physicalResult = activeAttempt?.physicalId?.let { physId ->
                    result.physicalCameraResults[physId]
                }
                val r = physicalResult ?: result
                _telemetry.value = LiveTelemetry(
                    iso = r.get(CaptureResult.SENSOR_SENSITIVITY),
                    shutterNs = r.get(CaptureResult.SENSOR_EXPOSURE_TIME),
                    aperture = r.get(CaptureResult.LENS_APERTURE) ?: activeLens?.apertureLabel?.removePrefix("f/")?.toFloatOrNull(),
                    focalLengthMm = r.get(CaptureResult.LENS_FOCAL_LENGTH),
                    focusDistance = r.get(CaptureResult.LENS_FOCUS_DISTANCE),
                )
            }
        }
    }

    private val stillCallback = object : CameraCaptureSession.CaptureCallback() {
        override fun onCaptureCompleted(
            session: CameraCaptureSession,
            request: CaptureRequest,
            result: TotalCaptureResult,
        ) {
            val still = activeStill ?: return
            val ts = result.get(CaptureResult.SENSOR_TIMESTAMP) ?: -1L
            val physicalResult = activeAttempt?.physicalId?.let { physId ->
                result.physicalCameraResults[physId]
            }
            // Prefer the physical result if present? DngCreator requires TotalCaptureResult!
            // Keep the TotalCaptureResult itself (Android DngCreator takes TotalCaptureResult).
            val _ignore = physicalResult
            if (ts >= 0L) {
                val img = pendingImages.remove(ts)
                if (img != null) {
                    writeStillAsync(still, img, result)
                } else {
                    pendingResults[ts] = result
                    still.result = result
                    trySingleFlightComplete(still)
                }
            } else {
                still.result = result
                trySingleFlightComplete(still)
            }
        }

        override fun onCaptureFailed(
            session: CameraCaptureSession,
            request: CaptureRequest,
            failure: android.hardware.camera2.CaptureFailure,
        ) {
            finishStillError("Capture failed (reason ${failure.reason})")
        }
    }

    private val onImageAvailable = ImageReader.OnImageAvailableListener { reader ->
        val img = reader.acquireNextImage() ?: return@OnImageAvailableListener
        val still = activeStill ?: run {
            img.close()
            return@OnImageAvailableListener
        }
        val ts = img.timestamp
        val matched = pendingResults.remove(ts)
        if (matched != null) {
            writeStillAsync(still, img, matched)
        } else {
            pendingImages[ts] = img
            still.image = img
            trySingleFlightComplete(still)
        }
    }

    private fun trySingleFlightComplete(still: PendingStill) {
        val img = still.image
        val res = still.result
        if (img != null && res != null && !still.finished.get()) {
            writeStillAsync(still, img, res)
        }
    }

    private fun writeStillAsync(still: PendingStill, image: Image, result: TotalCaptureResult) {
        if (!still.finished.compareAndSet(false, true)) {
            image.close()
            return
        }
        captureTimeoutRunnable?.let { handler?.removeCallbacks(it) }
        activeStill = null
        pendingImages.values.forEach { runCatching { it.close() } }
        pendingImages.clear()
        pendingResults.clear()

        Thread({
            val isRaw = still.format == CaptureFormat.RawDng && image.format == ImageFormat.RAW_SENSOR
            val fileName = ExposureMath.captureFileName(System.currentTimeMillis(), isRaw)
            val captureDir = File(context.filesDir, "captures").apply { mkdirs() }
            val outFile = File(captureDir, fileName)
            try {
                if (isRaw) {
                    val dng = DngCreator(still.characteristics, result)
                    try {
                        val sensorOri = still.characteristics.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
                        val exifOri = ExposureMath.computeDngExifOrientation(
                            sensorOri,
                            still.deviceDegrees,
                            still.frontFacing,
                        )
                        dng.setOrientation(exifOri)
                        outFile.outputStream().use { stream ->
                            dng.writeImage(stream, image)
                        }
                    } finally {
                        dng.close()
                    }
                } else {
                    val buf = image.planes[0].buffer
                    val bytes = ByteArray(buf.remaining())
                    buf.get(bytes)
                    outFile.outputStream().use { it.write(bytes) }
                }

                var savedGallery = false
                if (still.saveToGallery) {
                    savedGallery = runCatching { saveToMediaStore(outFile, fileName, isRaw) }.getOrElse { e ->
                        Log.w(TAG, "MediaStore save failed: ${e.message}")
                        false
                    }
                }
                _capturing.value = false
                still.onSaved(CapturedPhoto(outFile, fileName, isRaw, savedGallery))
            } catch (e: Exception) {
                Log.e(TAG, "Failed writing capture: ${e.message}", e)
                outFile.delete()
                _capturing.value = false
                still.onError(e.message ?: "Failed saving photo")
            } finally {
                image.close()
            }
        }, "NegsCaptureWrite").start()
    }

    private fun saveToMediaStore(source: File, fileName: String, isRaw: Boolean): Boolean {
        val resolver = context.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.Images.Media.DISPLAY_NAME, fileName)
            put(MediaStore.Images.Media.MIME_TYPE, if (isRaw) "image/x-adobe-dng" else "image/jpeg")
            put(MediaStore.Images.Media.RELATIVE_PATH, "${Environment.DIRECTORY_DCIM}/Negs")
            put(MediaStore.Images.Media.IS_PENDING, 1)
        }
        val uri = resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values) ?: return false
        try {
            resolver.openOutputStream(uri)?.use { out ->
                source.inputStream().use { input -> input.copyTo(out, 1 shl 16) }
            } ?: return false
            values.clear()
            values.put(MediaStore.Images.Media.IS_PENDING, 0)
            resolver.update(uri, values, null, null)
            return true
        } catch (e: Exception) {
            resolver.delete(uri, null, null)
            throw e
        }
    }

    private fun finishStillError(msg: String) {
        captureTimeoutRunnable?.let { handler?.removeCallbacks(it) }
        val still = activeStill
        activeStill = null
        pendingImages.values.forEach { runCatching { it.close() } }
        pendingImages.clear()
        pendingResults.clear()
        waitingForPrecapture = false
        _capturing.value = false
        if (still != null && still.finished.compareAndSet(false, true)) {
            still.onError(msg)
        }
    }

    private fun closeCameraLocked() {
        waitingForPrecapture = false
        captureTimeoutRunnable?.let { handler?.removeCallbacks(it) }
        focusResetRunnable?.let { handler?.removeCallbacks(it) }
        runCatching { captureSession?.close() }
        captureSession = null
        previewBuilder = null
        runCatching { cameraDevice?.close() }
        cameraDevice = null
        runCatching { imageReader?.close() }
        imageReader = null
        activeStill?.let {
            if (it.finished.compareAndSet(false, true)) {
                it.image?.close()
            }
        }
        activeStill = null
        pendingImages.values.forEach { runCatching { it.close() } }
        pendingImages.clear()
        pendingResults.clear()
        _capturing.value = false
    }

    private fun choosePreviewSize(sizes: Array<out Size>, targetAspect: Float): Size {
        if (sizes.isEmpty()) return Size(1440, 1080)
        val matching = sizes.filter {
            val aspect = it.width.toFloat() / max(it.height, 1).toFloat()
            abs(aspect - targetAspect) < 0.08f && max(it.width, it.height) <= 1920
        }
        if (matching.isNotEmpty()) {
            return matching.maxByOrNull { it.width.toLong() * it.height.toLong() }!!
        }
        val capped = sizes.filter { max(it.width, it.height) <= 1920 }
        val pool = if (capped.isNotEmpty()) capped else sizes.toList()
        return pool.minWithOrNull(
            compareBy<Size>(
                { abs(it.width.toFloat() / max(it.height, 1).toFloat() - targetAspect) },
                { -min(it.width, it.height) },
            ),
        ) ?: sizes.first()
    }

    companion object {
        private const val TAG = "NegsCamera2"
    }
}
