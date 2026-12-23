package dev.negs.app

import android.graphics.ImageFormat
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import android.os.Build
import android.util.Log
import android.util.Rational
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

enum class LensFacing { Back, Front }

enum class CaptureFormat { RawDng, Jpeg }

/** How [Camera2Controller] activates a lens on OEM Camera2 stacks. */
enum class LensOpenMode {
    /** Open the physical/standalone camera ID directly. */
    DirectPhysical,

    /** Open the logical multi-camera wrapper and route streams to a physical ID. */
    LogicalPhysicalStream,

    /** Open the logical multi-camera wrapper and apply CONTROL_ZOOM_RATIO / crop. */
    LogicalZoomRatio,
}

/** Pure-data snapshot of a Camera2 camera or physical sub-camera descriptor. */
data class RawLensDescriptor(
    val cameraId: String,
    val parentLogicalId: String? = null,
    val facing: LensFacing,
    val isLogicalMultiCamera: Boolean = false,
    val physicalIds: List<String> = emptyList(),
    val focalLengthMm: Float,
    val sensorWidthMm: Float,
    val sensorHeightMm: Float,
    val aperture: Float,
    val supportsRaw: Boolean,
    val maxRawWidth: Int,
    val maxRawHeight: Int,
    val maxJpegWidth: Int,
    val maxJpegHeight: Int,
    val sensorOrientation: Int = 90,
    val minIso: Int = 50,
    val maxIso: Int = 3200,
    val minExposureNs: Long = 100_000L,
    val maxExposureNs: Long = 1_000_000_000L,
    val aeCompMin: Int = -6,
    val aeCompMax: Int = 6,
    val aeCompStep: Float = 1f / 3f,
    val minFocusDistance: Float = 0f,
    val hasFlash: Boolean = false,
    val minZoomRatio: Float = 1f,
    val maxZoomRatio: Float = 1f,
    val activeArrayWidth: Int = 0,
    val activeArrayHeight: Int = 0,
    val directlyOpenable: Boolean = true,
) {
    val maxJpegPixels: Long get() = maxJpegWidth.toLong() * maxJpegHeight.toLong()
    val maxRawPixels: Long get() = maxRawWidth.toLong() * maxRawHeight.toLong()
    val bestPixels: Long get() = max(maxRawPixels, maxJpegPixels)
    val equiv35mm: Float get() = CameraLensDiscovery.equiv35mm(focalLengthMm, sensorWidthMm, sensorHeightMm)
}

/** A user-selectable camera lens with primary open target and OEM fallbacks. */
data class CameraLens(
    val id: String,
    val openCameraId: String,
    val physicalCameraId: String?,
    val fallbackLogicalId: String?,
    val fallbackPhysicalId: String?,
    val fallbackZoomRatio: Float?,
    val openMode: LensOpenMode,
    val facing: LensFacing,
    val equiv35mm: Float,
    val zoomLabel: String,
    val focalLabel: String,
    val apertureLabel: String,
    val supportsRaw: Boolean,
    val rawWidth: Int,
    val rawHeight: Int,
    val jpegWidth: Int,
    val jpegHeight: Int,
    val sensorOrientation: Int,
    val minIso: Int,
    val maxIso: Int,
    val minExposureNs: Long,
    val maxExposureNs: Long,
    val aeCompMin: Int,
    val aeCompMax: Int,
    val aeCompStep: Float,
    val minFocusDistance: Float,
    val hasFlash: Boolean,
    val activeArrayWidth: Int,
    val activeArrayHeight: Int,
    val minZoomRatio: Float,
    val maxZoomRatio: Float,
)

data class LensCatalog(
    val backLenses: List<CameraLens>,
    val frontLenses: List<CameraLens>,
    val defaultBackIndex: Int,
) {
    val hasAny: Boolean get() = backLenses.isNotEmpty() || frontLenses.isNotEmpty()
    val defaultBack: CameraLens? get() = backLenses.getOrNull(defaultBackIndex) ?: backLenses.firstOrNull()
}

/**
 * Discovers every physical lens on single- and multi-camera Android phones
 * (including quad-camera flagships such as the Oppo Find X9 Ultra), deduplicates
 * standalone vs. logical physical IDs, and attaches fallback open strategies.
 */
object CameraLensDiscovery {
    private const val TAG = "NegsCamera"
    private const val FULL_FRAME_DIAGONAL_MM = 43.2666f

    /** Equivalent 35mm focal length from physical focal length and sensor size. */
    fun equiv35mm(focalMm: Float, sensorW: Float, sensorH: Float): Float {
        if (focalMm <= 0f || sensorW <= 0f || sensorH <= 0f) return 0f
        val diag = hypot(sensorW.toDouble(), sensorH.toDouble()).toFloat()
        if (diag <= 0f) return 0f
        return focalMm * (FULL_FRAME_DIAGONAL_MM / diag)
    }

    /** Formats a relative zoom ratio as `0.6×`, `1×`, `3×`, `6×`, etc. */
    fun formatZoomLabel(ratio: Float): String {
        val safe = if (ratio.isFinite() && ratio > 0f) ratio else 1f
        val roundedInt = safe.roundToInt()
        if (roundedInt >= 1 && abs(safe - roundedInt) < 0.08f) {
            return "${roundedInt}×"
        }
        val tenths = (safe * 10f).roundToInt()
        if (tenths % 10 == 0 && tenths >= 10) {
            return "${tenths / 10}×"
        }
        return "${tenths / 10}.${tenths % 10}×"
    }

    private fun formatAperture(aperture: Float): String {
        if (aperture <= 0f || !aperture.isFinite()) return ""
        val tenths = (aperture * 10f).roundToInt()
        return if (tenths % 10 == 0) "f/${tenths / 10}" else "f/${tenths / 10}.${tenths % 10}"
    }

    private fun isUsable(d: RawLensDescriptor): Boolean =
        d.focalLengthMm > 0f &&
            d.sensorWidthMm > 0f &&
            d.sensorHeightMm > 0f &&
            d.maxJpegWidth > 0 &&
            d.maxJpegHeight > 0 &&
            d.equiv35mm > 5f &&
            d.equiv35mm < 600f

    private fun isSamePhysicalLens(a: RawLensDescriptor, b: RawLensDescriptor): Boolean {
        val ea = a.equiv35mm
        val eb = b.equiv35mm
        val relFocal = abs(ea - eb) / max(min(ea, eb), 1f)
        if (relFocal > 0.08f) return false
        if (a.aperture > 0f && b.aperture > 0f) {
            val relAp = abs(a.aperture - b.aperture) / max(min(a.aperture, b.aperture), 0.1f)
            if (relAp > 0.15f) return false
        }
        return true
    }

    private fun pickBetter(a: RawLensDescriptor, b: RawLensDescriptor): RawLensDescriptor {
        // Prefer RAW support, then directly openable standalone IDs, then higher resolution.
        if (a.supportsRaw != b.supportsRaw) return if (a.supportsRaw) a else b
        if (a.directlyOpenable != b.directlyOpenable) return if (a.directlyOpenable) a else b
        return if (a.bestPixels >= b.bestPixels) a else b
    }

    private data class LensGroup(
        val winner: RawLensDescriptor,
        val members: List<RawLensDescriptor>,
    )

    private fun buildSide(
        rawSide: List<RawLensDescriptor>,
        facing: LensFacing,
    ): Pair<List<CameraLens>, Int> {
        val usable = rawSide.filter(::isUsable)
        if (usable.isEmpty()) return emptyList<CameraLens>() to 0

        val logicalWrappers = usable.filter { it.isLogicalMultiCamera && it.physicalIds.size >= 2 }
        val nonLogical = usable.filter { !it.isLogicalMultiCamera || it.physicalIds.size < 2 }

        // If we have >= 2 physical/non-logical rear lenses, hide the composite logical wrapper
        // and keep it strictly as a fallback open target.
        val candidates = if (facing == LensFacing.Back && nonLogical.size >= 2) {
            nonLogical
        } else if (nonLogical.isNotEmpty()) {
            nonLogical
        } else {
            usable
        }

        // Group candidates representing the same physical optics (e.g., standalone ID "2"
        // and logical sub-camera ID "2" under logical wrapper "0").
        val groups = mutableListOf<LensGroup>()
        for (desc in candidates) {
            val idx = groups.indexOfFirst { isSamePhysicalLens(it.winner, desc) }
            if (idx >= 0) {
                val g = groups[idx]
                groups[idx] = LensGroup(pickBetter(g.winner, desc), g.members + desc)
            } else {
                groups += LensGroup(desc, listOf(desc))
            }
        }

        val sortedGroups = groups.sortedBy { it.winner.equiv35mm }

        // Identify the 1× main lens: closest to 24mm, preferring the 20–30mm wide range,
        // breaking ties by RAW capability and sensor resolution.
        val defaultIdx = if (facing == LensFacing.Back) {
            sortedGroups.indices.minWithOrNull(
                compareBy<Int>(
                    { if (sortedGroups[it].winner.equiv35mm in 20f..30f) 0 else 1 },
                    { abs(sortedGroups[it].winner.equiv35mm - 24f) },
                    { if (sortedGroups[it].winner.supportsRaw) 0 else 1 },
                    { -sortedGroups[it].winner.bestPixels },
                ),
            ) ?: 0
        } else {
            0
        }

        val mainEquiv = sortedGroups[defaultIdx].winner.equiv35mm.coerceAtLeast(1f)
        val primaryLogical = logicalWrappers.maxByOrNull { it.physicalIds.size }

        val lenses = sortedGroups.mapIndexed { idx, group ->
            val w = group.winner
            val logicalMember = group.members.firstOrNull { it.parentLogicalId != null }
            val fallbackLogical = logicalMember?.parentLogicalId
                ?: primaryLogical?.takeIf { facing == LensFacing.Back }?.cameraId
            val fallbackPhysical = logicalMember?.cameraId
                ?: if (fallbackLogical != null && w.cameraId in (primaryLogical?.physicalIds.orEmpty())) {
                    w.cameraId
                } else {
                    null
                }
            val ratio = if (facing == LensFacing.Back) w.equiv35mm / mainEquiv else 1f
            val clampedFallbackZoom = primaryLogical?.let { pl ->
                ratio.coerceIn(pl.minZoomRatio, pl.maxZoomRatio)
            } ?: ratio.coerceAtLeast(0.5f)

            val openMode: LensOpenMode
            val openId: String
            val physicalId: String?
            when {
                w.directlyOpenable -> {
                    openMode = LensOpenMode.DirectPhysical
                    openId = w.cameraId
                    physicalId = null
                }
                logicalMember?.parentLogicalId != null -> {
                    openMode = LensOpenMode.LogicalPhysicalStream
                    openId = logicalMember.parentLogicalId
                    physicalId = logicalMember.cameraId
                }
                fallbackLogical != null -> {
                    openMode = LensOpenMode.LogicalZoomRatio
                    openId = fallbackLogical
                    physicalId = null
                }
                else -> {
                    openMode = LensOpenMode.DirectPhysical
                    openId = w.cameraId
                    physicalId = null
                }
            }

            val roundedMm = w.equiv35mm.roundToInt()
            val zoomLabel = if (facing == LensFacing.Back) {
                if (idx == defaultIdx) "1×" else formatZoomLabel(ratio)
            } else {
                "${roundedMm}mm"
            }

            CameraLens(
                id = "${facing.name.lowercase()}_${openId}_${physicalId ?: w.cameraId}_$idx",
                openCameraId = openId,
                physicalCameraId = physicalId,
                fallbackLogicalId = fallbackLogical,
                fallbackPhysicalId = fallbackPhysical,
                fallbackZoomRatio = if (fallbackLogical != null) clampedFallbackZoom else null,
                openMode = openMode,
                facing = facing,
                equiv35mm = w.equiv35mm,
                zoomLabel = zoomLabel,
                focalLabel = "${roundedMm}mm",
                apertureLabel = formatAperture(w.aperture),
                supportsRaw = w.supportsRaw,
                rawWidth = w.maxRawWidth,
                rawHeight = w.maxRawHeight,
                jpegWidth = w.maxJpegWidth,
                jpegHeight = w.maxJpegHeight,
                sensorOrientation = w.sensorOrientation,
                minIso = w.minIso,
                maxIso = w.maxIso,
                minExposureNs = w.minExposureNs,
                maxExposureNs = w.maxExposureNs,
                aeCompMin = w.aeCompMin,
                aeCompMax = w.aeCompMax,
                aeCompStep = w.aeCompStep,
                minFocusDistance = w.minFocusDistance,
                hasFlash = w.hasFlash,
                activeArrayWidth = w.activeArrayWidth,
                activeArrayHeight = w.activeArrayHeight,
                minZoomRatio = w.minZoomRatio,
                maxZoomRatio = w.maxZoomRatio,
            )
        }
        return lenses to defaultIdx
    }

    /** Builds a clean, deduplicated [LensCatalog] from raw descriptors (pure Kotlin, unit-testable). */
    fun buildCatalog(descriptors: List<RawLensDescriptor>): LensCatalog {
        val (back, defaultBack) = buildSide(descriptors.filter { it.facing == LensFacing.Back }, LensFacing.Back)
        val (front, _) = buildSide(descriptors.filter { it.facing == LensFacing.Front }, LensFacing.Front)
        return LensCatalog(backLenses = back, frontLenses = front, defaultBackIndex = defaultBack)
    }

    /** Enumerates Camera2 logical and physical camera IDs safely across OEM implementations. */
    fun discover(manager: CameraManager): LensCatalog {
        val descriptors = mutableListOf<RawLensDescriptor>()
        val topLevelIds = try {
            manager.cameraIdList.toList()
        } catch (e: Exception) {
            Log.e(TAG, "cameraIdList failed: ${e.message}")
            return LensCatalog(emptyList(), emptyList(), 0)
        }
        val topLevelSet = topLevelIds.toSet()

        for (id in topLevelIds) {
            val chars = try {
                manager.getCameraCharacteristics(id)
            } catch (e: Exception) {
                Log.w(TAG, "Skipping camera $id: ${e.message}")
                continue
            }
            val desc = toDescriptor(id, parentLogicalId = null, chars = chars, directlyOpenable = true)
            if (desc != null) descriptors += desc

            if (desc?.isLogicalMultiCamera == true) {
                for (physId in desc.physicalIds) {
                    val physChars = try {
                        manager.getCameraCharacteristics(physId)
                    } catch (e: Exception) {
                        Log.w(TAG, "Skipping physical camera $physId (parent $id): ${e.message}")
                        continue
                    }
                    val physDesc = toDescriptor(
                        cameraId = physId,
                        parentLogicalId = id,
                        chars = physChars,
                        directlyOpenable = physId in topLevelSet,
                    )
                    if (physDesc != null) descriptors += physDesc
                }
            }
        }
        val catalog = buildCatalog(descriptors)
        Log.i(
            TAG,
            "Discovered ${catalog.backLenses.size} back lenses (${
                catalog.backLenses.joinToString { "${it.zoomLabel} ${it.focalLabel} ${if (it.supportsRaw) "RAW" else "JPG"} [${it.openMode}:${it.openCameraId}/${it.physicalCameraId ?: "-"}]" }
            }), ${catalog.frontLenses.size} front",
        )
        return catalog
    }

    private fun toDescriptor(
        cameraId: String,
        parentLogicalId: String?,
        chars: CameraCharacteristics,
        directlyOpenable: Boolean,
    ): RawLensDescriptor? {
        val facingRaw = chars.get(CameraCharacteristics.LENS_FACING) ?: return null
        val facing = when (facingRaw) {
            CameraCharacteristics.LENS_FACING_BACK -> LensFacing.Back
            CameraCharacteristics.LENS_FACING_FRONT -> LensFacing.Front
            else -> return null
        }
        val focal = chars.get(CameraCharacteristics.LENS_INFO_AVAILABLE_FOCAL_LENGTHS)?.firstOrNull() ?: 0f
        val sensorSize = chars.get(CameraCharacteristics.SENSOR_INFO_PHYSICAL_SIZE) ?: return null
        val aperture = chars.get(CameraCharacteristics.LENS_INFO_AVAILABLE_APERTURES)?.firstOrNull() ?: 0f
        val caps = chars.get(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES) ?: IntArray(0)
        val isLogical = CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES_LOGICAL_MULTI_CAMERA in caps
        val hasRawCap = CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES_RAW in caps
        val map = chars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP) ?: return null

        val jpegSizes = map.getOutputSizes(ImageFormat.JPEG).orEmpty()
        val bestJpeg = jpegSizes.maxByOrNull { it.width.toLong() * it.height.toLong() } ?: return null
        val rawSizes = if (hasRawCap) map.getOutputSizes(ImageFormat.RAW_SENSOR).orEmpty() else emptyArray()
        val bestRaw = rawSizes.maxByOrNull { it.width.toLong() * it.height.toLong() }

        val physicalIds = if (isLogical) chars.physicalCameraIds.sorted() else emptyList()
        val isoRange = chars.get(CameraCharacteristics.SENSOR_INFO_SENSITIVITY_RANGE)
        val expRange = chars.get(CameraCharacteristics.SENSOR_INFO_EXPOSURE_TIME_RANGE)
        val aeRange = chars.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_RANGE)
        val aeStep: Rational? = chars.get(CameraCharacteristics.CONTROL_AE_COMPENSATION_STEP)
        val activeArray = chars.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE)
        val zoomRange = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            chars.get(CameraCharacteristics.CONTROL_ZOOM_RATIO_RANGE)
        } else {
            null
        }

        return RawLensDescriptor(
            cameraId = cameraId,
            parentLogicalId = parentLogicalId,
            facing = facing,
            isLogicalMultiCamera = isLogical,
            physicalIds = physicalIds,
            focalLengthMm = focal,
            sensorWidthMm = sensorSize.width,
            sensorHeightMm = sensorSize.height,
            aperture = aperture,
            supportsRaw = bestRaw != null,
            maxRawWidth = bestRaw?.width ?: 0,
            maxRawHeight = bestRaw?.height ?: 0,
            maxJpegWidth = bestJpeg.width,
            maxJpegHeight = bestJpeg.height,
            sensorOrientation = chars.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90,
            minIso = isoRange?.lower ?: 50,
            maxIso = isoRange?.upper ?: 3200,
            minExposureNs = expRange?.lower ?: 100_000L,
            maxExposureNs = expRange?.upper ?: 1_000_000_000L,
            aeCompMin = aeRange?.lower ?: -6,
            aeCompMax = aeRange?.upper ?: 6,
            aeCompStep = aeStep?.toFloat()?.takeIf { it > 0f && it.isFinite() } ?: (1f / 3f),
            minFocusDistance = chars.get(CameraCharacteristics.LENS_INFO_MINIMUM_FOCUS_DISTANCE) ?: 0f,
            hasFlash = chars.get(CameraCharacteristics.FLASH_INFO_AVAILABLE) == true,
            minZoomRatio = zoomRange?.lower ?: 1f,
            maxZoomRatio = zoomRange?.upper ?: 1f,
            activeArrayWidth = activeArray?.width() ?: 0,
            activeArrayHeight = activeArray?.height() ?: 0,
            directlyOpenable = directlyOpenable,
        )
    }
}
