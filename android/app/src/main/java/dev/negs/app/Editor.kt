package dev.negs.app

import android.app.Application
import android.content.ComponentCallbacks2
import android.content.ContentValues
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.net.Uri
import android.os.Environment
import android.os.SystemClock
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sqrt

/** The photograph being edited: a copy of the picked file in the cache. */
data class Photo(val name: String, val file: File, val generation: Long)

/** What the film, paper and params make; rotation and the border are finishing. */
data class Edit(val film: String, val paper: String, val params: JsonObject)

/** A frame on screen: the developed photograph, or the original. */
data class Frame(val bitmap: Bitmap, val edit: Edit?, val interactive: Boolean)

/**
 * The editor (web/app.js, one photograph at a time): the edit as desktop
 * keeps it (the film, the paper and a complete RuntimeParams, from the
 * engine's defaults), renders it as it changes, newest first, and exports it.
 */
class Editor(app: Application) : AndroidViewModel(app) {
    private val context get() = getApplication<Application>()
    val memory = MemoryPolicy.measure(app)
    private lateinit var engine: Engine
    private var dataDir: File? = null
    private val prefs = app.getSharedPreferences("negs", android.content.Context.MODE_PRIVATE)

    var catalog by mutableStateOf<Catalog?>(null); private set
    var startupError by mutableStateOf<String?>(null); private set
    var photo by mutableStateOf<Photo?>(null); private set
    var edit by mutableStateOf(Edit("", "", JsonObject(emptyMap()))); private set
    var border by mutableStateOf(BorderSettings()); private set
    /** Clockwise quarter turns, applied when shown and exported. */
    var rotation by mutableStateOf(0); private set
    /** Mirrored left to right after crop, before rotation (`IoParams::flip`). */
    var flip by mutableStateOf(false); private set
    /** The crop, applied when shown and exported; the whole frame always develops. */
    var crop by mutableStateOf(CropSettings()); private set
    /** A crop under way: the editor shows the whole photograph and the crop's inspector. */
    var cropSession by mutableStateOf<CropSession?>(null); private set
    var frame by mutableStateOf<Frame?>(null); private set
    var original by mutableStateOf<Bitmap?>(null); private set
    var showingOriginal by mutableStateOf(false); private set
    var busy by mutableStateOf(false); private set
    var status by mutableStateOf(""); private set
    var message by mutableStateOf<Message?>(null); private set
    var exporting by mutableStateOf(false); private set
    var exportOptions by mutableStateOf(loadExportOptions()); private set
    var exportProgress by mutableStateOf<ExportProgress?>(null); private set
    var canUndo by mutableStateOf(false); private set
    var canRedo by mutableStateOf(false); private set
    var showHistogram by mutableStateOf(prefs.getBoolean("histogram", false)); private set
    var histogram by mutableStateOf<RgbHistogram?>(null); private set
    /** ⋮ › Show advanced controls, remembered across launches (web `advanced`). */
    var advanced by mutableStateOf(prefs.getBoolean("advanced", false)); private set

    fun chooseAdvanced(on: Boolean) {
        advanced = on
        prefs.edit().putBoolean("advanced", on).apply()
    }

    // ---- Native Camera preferences -----------------------------------------
    var cameraPreferRaw by mutableStateOf(prefs.getBoolean("cam_prefer_raw", true)); private set
    var cameraSaveToGallery by mutableStateOf(prefs.getBoolean("cam_save_gallery", true)); private set
    var cameraLiveLut by mutableStateOf(prefs.getBoolean("cam_live_lut", true)); private set
    var cameraFocusPeaking by mutableStateOf(prefs.getBoolean("cam_focus_peaking", true)); private set
    var cameraQuickShoot by mutableStateOf(prefs.getBoolean("cam_quick_shoot", false)); private set
    var cameraGrid by mutableStateOf(
        runCatching { GridMode.valueOf(prefs.getString("cam_grid", GridMode.Off.name) ?: GridMode.Off.name) }
            .getOrDefault(GridMode.Off),
    ); private set

    fun chooseCameraPreferRaw(on: Boolean) {
        cameraPreferRaw = on
        prefs.edit().putBoolean("cam_prefer_raw", on).apply()
    }

    fun chooseCameraSaveToGallery(on: Boolean) {
        cameraSaveToGallery = on
        prefs.edit().putBoolean("cam_save_gallery", on).apply()
    }

    fun chooseCameraLiveLut(on: Boolean) {
        cameraLiveLut = on
        prefs.edit().putBoolean("cam_live_lut", on).apply()
    }

    fun chooseCameraFocusPeaking(on: Boolean) {
        cameraFocusPeaking = on
        prefs.edit().putBoolean("cam_focus_peaking", on).apply()
    }

    fun chooseCameraQuickShoot(on: Boolean) {
        cameraQuickShoot = on
        prefs.edit().putBoolean("cam_quick_shoot", on).apply()
    }

    fun chooseCameraGrid(mode: GridMode) {
        cameraGrid = mode
        prefs.edit().putString("cam_grid", mode.name).apply()
    }

    private val cameraLutCache = object : LinkedHashMap<Pair<String, String>, Lut3D>(8, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<Pair<String, String>, Lut3D>?): Boolean =
            size > 8
    }
    /** The Stock tab's search. */
    var stockQuery by mutableStateOf("")
    /** The photograph's size as decoded, once the engine has read it. */
    var photoSize by mutableStateOf<Pair<Int, Int>?>(null); private set
    /** A camera RAW: Prep's white balance and brightness match apply. */
    var raw by mutableStateOf(false); private set
    /** The photograph has lens corrections, which shows their switch. */
    var lensSupported by mutableStateOf(false); private set
    /** The lens they are for, when they come from the lens database. */
    var databaseLens by mutableStateOf<String?>(null); private set

    data class Message(val text: String, val error: Boolean = false, val share: Uri? = null, val shareMime: String = "image/jpeg")

    private val undoStack = UndoStack()
    private var dragBase: EditSnapshot? = null
    private val sessionStore = SessionStore(app.filesDir)
    private var saveSessionJob: Job? = null
    private var openedExplicitly = false
    private var exportCancelFile: File? = null
    private var histogramJob: Job? = null

    private var generation = 0L
    private var dragging = false
    private val dirty = Channel<Unit>(Channel.CONFLATED)
    private var lastKey: String? = null
    private var dimensions: Pair<Int, Int>? = null
    /** Adaptive interactive drag scale (0.15..1.0 of settled size), targeting [BUDGET_MS]. */
    private var interactiveScale = 0.5
    /** Measured photo canvas viewport in pixels and current pinch/double-tap zoom. */
    private var viewportPx: Pair<Int, Int>? = null
    private var viewportZoom = 1f
    private var settledRenderedLongSide = 0
    private var settleJob: Job? = null
    private var viewportJob: Job? = null
    /** The engine has started and the catalog is read. */
    private val started = kotlinx.coroutines.CompletableDeferred<Unit>()

    init {
        viewModelScope.launch {
            try {
                status = tr("Preparing the film data…")
                val data = withContext(Dispatchers.IO) { EngineData.prepare(context) }
                dataDir = data
                engine = Engine(context, data, memory)
                status = tr("Starting the engine…")
                val loaded = Catalog.parse(engine.call("catalog"))
                catalog = loaded
                edit = filmEdit(Edit("", "kodak_portra_endura", loaded.defaults), "kodak_portra_400")
                undoStack.reset(currentSnapshot())
                syncUndoState()
                status = ""
                started.complete(Unit)
                if (!openedExplicitly && photo == null) {
                    restoreSession(loaded)
                }
                launch { reloadPresets() }
            } catch (e: Exception) {
                Log.e(Engine.TAG, "startup failed", e)
                startupError = e.message ?: e.toString()
            }
            for (signal in dirty) {
                render()
                // A settled frame of this edit: the brightness match, if it's due.
                if (!dragging && frame?.edit == edit && cropSession == null) reconcileMatch()
            }
        }
    }

    // ---- Undo / Redo & Session Persistence --------------------------------

    private fun currentSnapshot() = EditSnapshot(edit, crop, rotation, flip, border, match)

    private fun syncUndoState() {
        canUndo = undoStack.canUndo
        canRedo = undoStack.canRedo
    }

    private fun commitDrag() {
        val base = dragBase ?: return
        dragBase = null
        // A solve's answer during the drag is no step of the user's.
        if (base.copy(match = match) != currentSnapshot()) {
            undoStack.record(base)
            syncUndoState()
        }
    }

    private inline fun withUndo(mutate: () -> Unit) {
        commitDrag()
        val before = currentSnapshot()
        mutate()
        if (currentSnapshot() != before) {
            undoStack.record(before)
            syncUndoState()
        }
    }

    fun undo() {
        if (cropSession != null || exporting) return
        commitDrag()
        val prev = undoStack.undo(currentSnapshot()) ?: return
        applySnapshot(prev)
    }

    fun redo() {
        if (cropSession != null || exporting) return
        commitDrag()
        val next = undoStack.redo(currentSnapshot()) ?: return
        applySnapshot(next)
    }

    private fun applySnapshot(snapshot: EditSnapshot) {
        val editChanged = edit != snapshot.edit
        val cropChanged = crop != snapshot.crop
        val matchChanged = match != snapshot.match
        match = snapshot.match
        edit = snapshot.edit
        crop = snapshot.crop
        rotation = snapshot.rotation
        flip = snapshot.flip
        border = snapshot.border
        syncUndoState()
        // A restored match may be stale: the render loop solves it again.
        if (editChanged || matchChanged) {
            changed()
        } else {
            scheduleSaveSession()
            if (cropChanged) scheduleHistogram()
        }
    }

    private fun buildSavedSession(): SavedSession? {
        val currentPhoto = photo ?: return null
        return SavedSession(
            photoPath = currentPhoto.file.path,
            photoName = currentPhoto.name,
            raw = raw,
            film = edit.film,
            paper = edit.paper,
            params = edit.params,
            crop = crop,
            rotation = rotation,
            flip = flip,
            border = border,
            matchEnabled = match != null,
            matchOffset = exposureOffset(),
        )
    }

    private fun scheduleSaveSession() {
        if (photo == null) return
        saveSessionJob?.cancel()
        saveSessionJob = viewModelScope.launch {
            delay(300)
            val saved = buildSavedSession() ?: return@launch
            withContext(Dispatchers.IO) {
                runCatching { sessionStore.save(saved) }
                    .onFailure { Log.w(Engine.TAG, "session save: ${it.message}") }
            }
        }
    }

    private fun flushSaveSession() {
        saveSessionJob?.cancel()
        val saved = buildSavedSession() ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { sessionStore.save(saved) }
                .onFailure { Log.w(Engine.TAG, "session flush: ${it.message}") }
        }
    }

    private suspend fun restoreSession(loaded: Catalog) {
        val saved = withContext(Dispatchers.IO) { sessionStore.load() } ?: return
        if (openedExplicitly || photo != null) return
        val file = File(saved.photoPath)
        if (!withContext(Dispatchers.IO) { file.isFile }) return
        val film = if (loaded.stock(saved.film) != null) saved.film else edit.film
        val paper = if (loaded.stock(saved.paper) != null) saved.paper else edit.paper
        var params = restoredParams(loaded.defaults, saved.params)
        val upsampler = when (params.at("settings.rgb_to_raw_method").text()) {
            "arctic2026alpha02" -> "arctic2026beta04"
            "athanor2026beta1", "athanor2026beta2", "athanor2026beta2_1" -> "athanor2027"
            else -> null
        }
        if (upsampler != null) {
            params = params.with("settings.rgb_to_raw_method", upsampler.json())
        }
        if (saved.matchEnabled && saved.raw) {
            params = params.with("prep.exposure_ev", saved.matchOffset.coerceIn(-3.0, 3.0).json())
        }
        generation += 1
        photo = Photo(saved.photoName, file, generation)
        raw = saved.raw
        lensSupported = false
        databaseLens = null
        edit = Edit(film, paper, params)
        crop = saved.crop
        rotation = Crop.turns(saved.rotation)
        flip = saved.flip
        border = saved.border
        match = if (saved.matchEnabled && saved.raw) Match() else null
        matchFailure = null
        referenceFor = null
        frame = null
        original = null
        showingOriginal = false
        photoSize = null
        dimensions = null
        settledRenderedLongSide = 0
        viewportZoom = 1f
        cropSession = null
        lastKey = null
        dragBase = null
        histogramJob?.cancel()
        histogram = null
        undoStack.reset(currentSnapshot())
        syncUndoState()
        status = tr("Developing {name}…", "name" to saved.photoName)
        dirty.trySend(Unit)
    }

    // ---- The edit ---------------------------------------------------------

    fun get(path: String): JsonElement? = edit.params.at(path)
    fun defaultValue(path: String): JsonElement? = catalog?.defaults.at(path)
    fun isModified(path: String) = !sameValue(get(path), defaultValue(path))
    fun currentFilm(): Stock? = catalog?.stock(edit.film)
    fun currentPaper(): Stock? = catalog?.stock(edit.paper)

    fun setLensCorrection(on: Boolean) {
        withUndo { edit = edit.copy(params = edit.params.withLensCorrection(on)) }
        changed()
    }

    fun set(path: String, value: JsonElement, interactive: Boolean = false) {
        if (interactive) {
            if (dragBase == null) dragBase = currentSnapshot()
            edit = edit.copy(params = edit.params.with(path, value))
        } else {
            withUndo {
                edit = edit.copy(params = edit.params.with(path, value))
            }
        }
        changed(interactive)
    }

    private fun changed(interactive: Boolean = false) {
        dragging = interactive
        settleJob?.cancel()
        if (interactive) {
            // Safeguard (web/app.js settleTimer): settle even if drag ends without onValueChangeFinished.
            settleJob = viewModelScope.launch {
                delay(250)
                if (dragging) settle()
            }
        }
        scheduleSaveSession()
        dirty.trySend(Unit)
    }

    /** A slider's drag ended: the settled frame follows. */
    fun settle() {
        settleJob?.cancel()
        dragging = false
        commitDrag()
        scheduleSaveSession()
        dirty.trySend(Unit)
    }

    /** Reports the measured photo canvas extent in pixels and its current zoom. */
    fun updateViewport(widthPx: Int, heightPx: Int, zoom: Float = 1f) {
        if (widthPx <= 0 || heightPx <= 0) return
        val clampedZoom = zoom.coerceIn(1f, 8f)
        val prev = viewportPx
        val prevZoom = viewportZoom
        if (prev?.first == widthPx && prev.second == heightPx && abs(prevZoom - clampedZoom) < 0.01f) return
        viewportPx = widthPx to heightPx
        viewportZoom = clampedZoom
        val dims = dimensions ?: return
        if (photo == null || dragging || cropSession != null) return
        val want = settledLongSide(dims.first, dims.second)
        val needsRefresh = want > settledRenderedLongSide + 8 ||
            (clampedZoom <= 1.01f && settledRenderedLongSide > 0 && abs(want - settledRenderedLongSide) > 64)
        if (!needsRefresh) return
        viewportJob?.cancel()
        viewportJob = viewModelScope.launch {
            delay(140)
            if (!dragging && cropSession == null) dirty.trySend(Unit)
        }
    }

    /**
     * Target long side (in photograph pixels) for a settled preview covering
     * the fitted viewport at the current zoom (web/app.js `renderSide`),
     * bounded by `memory.maxPreviewSourcePixels` (~4.4 MP) and `previewLongSide`.
     */
    fun settledLongSide(photoW: Int, photoH: Int): Int {
        val long = max(photoW, photoH).toDouble().coerceAtLeast(1.0)
        val short = min(photoW, photoH).toDouble().coerceAtLeast(1.0)
        val (outW, outH) = Crop.outputSize(crop, rotation, photoW, photoH)
        val vp = viewportPx
        val fittedLong = if (vp != null && vp.first > 0 && vp.second > 0 && outW > 0 && outH > 0) {
            val fit = min(vp.first.toDouble() / outW, vp.second.toDouble() / outH)
            val displayLong = max(outW, outH) * fit * viewportZoom.toDouble().coerceIn(1.0, 8.0)
            val croppedLong = max(outW, outH).toDouble().coerceAtLeast(1.0)
            long * (displayLong / croppedLong)
        } else {
            memory.initialViewportLongSide.toDouble()
        }
        val maxByPixels = floor(sqrt(memory.maxPreviewSourcePixels.toDouble() * long / short))
        val cap = min(long, min(maxByPixels, memory.previewLongSide.toDouble()))
        return fittedLong.roundToInt().coerceIn(min(MIN_INTERACTIVE_SIDE, cap.toInt().coerceAtLeast(1)), cap.toInt().coerceAtLeast(1))
    }

    /**
     * A new film brings its own grain, DIR and halation presets; a slide
     * scans directly, and a film with a target paper prints on it (macOS
     * EditorModel.chooseFilm).
     */
    fun chooseFilm(id: String) {
        withUndo { edit = filmEdit(edit, id) }
        changed()
    }

    private fun filmEdit(from: Edit, id: String): Edit {
        val catalog = catalog ?: return from
        var params = from.params.with("film_render.development_time", JsonNull)
        for (path in STOCK_PRESET_PATHS) params = params.with(path, JsonNull)
        val film = catalog.stock(id) ?: return from.copy(film = id, params = params)
        params = params.with("io.scan_film", film.positive.json())
        var paper = from.paper
        if (film.targetPrint != null && catalog.papers.any { it.id == film.targetPrint } && paper != film.targetPrint) {
            paper = film.targetPrint
            params = params.with("print_render.development_time", JsonNull)
        }
        return Edit(id, paper, params)
    }

    fun choosePaper(id: String) {
        withUndo { edit = paperEdit(edit, id) }
        changed()
    }

    private fun paperEdit(from: Edit, id: String) =
        from.copy(paper = id, params = from.params.with("print_render.development_time", JsonNull))

    fun setScanFilm(scan: Boolean) {
        withUndo {
            edit = edit.copy(params = edit.params.with("io.scan_film", scan.json()))
        }
        changed()
    }

    fun setFilmDevelopmentTime(time: Double?) {
        withUndo {
            edit = edit.copy(params = edit.params.with("film_render.development_time", time?.json() ?: JsonNull))
        }
        changed()
    }

    fun setPaperDevelopmentTime(time: Double?) {
        withUndo {
            edit = edit.copy(params = edit.params.with("print_render.development_time", time?.json() ?: JsonNull))
        }
        changed()
    }

    /** Restores the defaults, keeping the film and paper (macOS EditorModel.reset). */
    fun resetAdjustments() {
        val catalog = catalog ?: return
        val scan = catalog.stock(edit.film)?.positive ?: false
        withUndo {
            edit = edit.copy(params = catalog.defaults.with("io.scan_film", scan.json()))
            match = newMatch()
        }
        changed()
    }

    fun rotate(quarterTurns: Int) {
        val session = cropSession
        if (session != null) {
            session.rotate(quarterTurns)
        } else {
            withUndo { rotation = Crop.turns(rotation + quarterTurns) }
            scheduleSaveSession()
        }
    }

    fun toggleFlip() {
        val session = cropSession
        if (session != null) {
            session.toggleFlip()
        } else {
            withUndo { flip = !flip }
            scheduleSaveSession()
        }
    }

    // ---- Crop -----------------------------------------------------------------

    /** The photograph's size as decoded: what the crop and border measure. */
    fun sourceSize(): Pair<Int, Int>? = photoSize ?: frame?.bitmap?.let { it.width to it.height }

    /** The exported photograph's size before its border: cropped and turned. */
    fun outputSize(): Pair<Int, Int>? = sourceSize()?.let { (w, h) -> Crop.outputSize(crop, rotation, w, h) }

    fun beginCrop() {
        if (cropSession != null || exporting) return
        val (w, h) = sourceSize() ?: return
        if (frame == null) return
        showingOriginal = false
        cropSession = CropSession(crop, w, h, rotation, flip)
    }

    fun endCrop(apply: Boolean) {
        val session = cropSession ?: return
        if (apply) {
            withUndo {
                crop = session.committed()
                rotation = session.rotation
                flip = session.flip
            }
            scheduleSaveSession()
            scheduleHistogram()
        }
        cropSession = null
        // A pending brightness match waited for the crop.
        dirty.trySend(Unit)
    }

    fun updateBorder(interactive: Boolean = false, change: (BorderSettings) -> BorderSettings) {
        if (interactive) {
            if (dragBase == null) dragBase = currentSnapshot()
            border = change(border)
        } else {
            withUndo { border = change(border) }
        }
        scheduleSaveSession()
    }

    // Grain lanes are null until edited: the engine then uses the film's
    // preset, which the catalog resolves (macOS EditorModel.stockNumber).
    fun filmIsBW() = catalog?.stock(edit.film)?.bw ?: false
    fun stockDefaults(path: String) = catalog?.stock(edit.film)?.grain?.get(path.substringAfterLast('.')) ?: emptyList()
    fun stockValues(path: String) = get(path).numbers().ifEmpty { stockDefaults(path) }

    fun setStock(path: String, index: Int, value: Double, interactive: Boolean) {
        val values = stockValues(path).toMutableList()
        if (index >= values.size) return
        values[index] = value
        val preset = stockDefaults(path)
        val atPreset = values.size == preset.size && values.indices.all { near(values[it], preset[it]) }
        set(path, if (atPreset) JsonNull else values.json(), interactive)
    }

    // ---- Opening ------------------------------------------------------------

    /**
     * Opens the photograph at `uri`: copied into app storage (`filesDir/photo`),
     * where the engine reads it and it survives process death. The edit stays,
     * as the web app keeps it for the next photo.
     */
    fun open(uri: Uri) {
        openedExplicitly = true
        viewModelScope.launch {
            busy = true
            try {
                started.await()
                val name = withContext(Dispatchers.IO) { displayName(uri) } ?: "photo.jpg"
                val file = withContext(Dispatchers.IO) {
                    val dir = File(context.filesDir, "photo")
                    dir.deleteRecursively()
                    dir.mkdirs()
                    val target = File(dir, name.replace('/', '_'))
                    context.contentResolver.openInputStream(uri)!!.use { input ->
                        target.outputStream().use { input.copyTo(it, 1 shl 16) }
                    }
                    target
                }
                loadPreparedPhoto(name, file)
            } catch (e: Exception) {
                message = Message(tr("Couldn’t open the photo: {message}", "message" to e.message), error = true)
            } finally {
                busy = false
            }
        }
    }

    /** Opens a photo captured by the built-in Camera2 camera (already on disk). */
    fun openCapturedFile(source: File, name: String) {
        openedExplicitly = true
        viewModelScope.launch {
            busy = true
            try {
                started.await()
                val file = withContext(Dispatchers.IO) {
                    val dir = File(context.filesDir, "photo")
                    dir.deleteRecursively()
                    dir.mkdirs()
                    val target = File(dir, name.replace('/', '_'))
                    source.inputStream().use { input ->
                        target.outputStream().use { input.copyTo(it, 1 shl 16) }
                    }
                    target
                }
                loadPreparedPhoto(name, file)
            } catch (e: Exception) {
                message = Message(tr("Couldn’t open the photo: {message}", "message" to e.message), error = true)
            } finally {
                busy = false
            }
        }
    }

    private fun loadPreparedPhoto(name: String, file: File) {
        generation += 1
        photo = Photo(name, file, generation)
        frame = null
        original = null
        showingOriginal = false
        histogramJob?.cancel()
        histogram = null
        photoSize = null
        dimensions = null
        settledRenderedLongSide = 0
        viewportZoom = 1f
        rotation = 0
        flip = false
        crop = CropSettings()
        cropSession = null
        lastKey = null
        dragBase = null
        thumbnails.clear()
        presetThumbnails.clear()
        // The exposure above the last photograph's match carries
        // over; the match is solved anew once the engine confirms RAW
        // status on the first render (macOS EditorModel.open).
        val offset = (get("prep.exposure_ev").number() ?: 0.0) - (match?.ev ?: 0.0)
        raw = false
        match = null
        matchFailure = null
        referenceFor = null
        lensSupported = false
        databaseLens = null
        edit = edit.copy(params = edit.params.with("prep.exposure_ev", offset.coerceIn(-3.0, 3.0).json()).withLensCorrection(true))
        undoStack.reset(currentSnapshot())
        syncUndoState()
        status = tr("Developing {name}…", "name" to name)
        changed()
    }

    /** The web app's sample photograph (web/sample), shipped in the app. */
    fun openSample() {
        viewModelScope.launch {
            val file = withContext(Dispatchers.IO) {
                File(context.cacheDir, "DSC_6377.dng").also { target ->
                    if (!target.exists()) context.assets.open("samples/DSC_6377.dng").use { input -> target.outputStream().use { input.copyTo(it) } }
                }
            }
            open(Uri.fromFile(file))
        }
    }

    private fun displayName(uri: Uri): String? = if (uri.scheme == "file") uri.lastPathSegment else
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }

    // ---- Rendering ----------------------------------------------------------

    private fun renderFields(photo: Photo, edit: Edit, previewPath: File, scale: Double?): JsonObject = buildJsonObject {
        put("input", photo.file.path)
        put("source_generation", photo.generation)
        put("film", edit.film)
        put("paper", edit.paper)
        put("params", edit.params)
        put("limit_preview", true)
        put("preview_path", previewPath.path)
        if (scale != null && scale < 1.0) put("interactive_scale", scale)
    }

    /**
     * The newest edit, once: a settled frame sized to the fitted viewport
     * (growing on zoom up to ~4.4 MP), or while a slider moves an adaptive
     * smaller frame targeting [BUDGET_MS] (web/app.js). Edits made meanwhile
     * wait for it, and only the last of them renders next.
     */
    private suspend fun render() {
        val photo = photo ?: return
        val edit = edit
        val interactive = dragging
        val scale = dimensions?.let { (w, h) ->
            val photoLong = max(w, h).toDouble()
            val settledSide = settledLongSide(w, h)
            val targetSide = if (interactive) {
                max(MIN_INTERACTIVE_SIDE, (settledSide * interactiveScale).roundToInt()).coerceAtMost(settledSide)
            } else {
                settledSide
            }
            (targetSide.toDouble() / photoLong).coerceAtMost(1.0)
        } ?: 0.25
        val key = listOf(photo.generation, edit, (scale * 1000.0).roundToInt()).toString()
        if (key == lastKey) return
        busy = true
        val preview = File(context.cacheDir, "preview-${photo.generation % 2}.rgba")
        val t0 = SystemClock.elapsedRealtime()
        try {
            val result = engine.call("render", renderFields(photo, edit, preview, scale), timeoutMs = 45_000L)
            val width = result["width"].number()!!.toInt()
            val height = result["height"].number()!!.toInt()
            if (dimensions == null) {
                val pw = result["photo_width"].number()?.toInt()
                val ph = result["photo_height"].number()?.toInt()
                if (pw != null && ph != null) {
                    dimensions = pw to ph
                    // The first frame was a quick one; the settled frame follows.
                    dirty.trySend(Unit)
                }
            }
            val sw = result["source_width"].number()?.toInt()
            val sh = result["source_height"].number()?.toInt()
            if (sw != null && sh != null) photoSize = sw to sh
            result["raw"]?.bool()?.let { isRaw ->
                if (photo.generation == this.photo?.generation && raw != isRaw) {
                    raw = isRaw
                    if (isRaw && match == null && matchNewRaws) {
                        match = Match()
                        undoStack.startMatch(Match())
                    } else if (!isRaw) {
                        match = null
                        matchFailure = null
                    }
                    scheduleSaveSession()
                }
            }
            if (photo.generation == this.photo?.generation) {
                lensSupported = result["lens_correction_supported"].bool() == true
                databaseLens = result["lens_correction_lens"].text()
            }
            val bitmap = withContext(Dispatchers.IO) { readRgba(preview, width, height) }
            val frameWallMs = (SystemClock.elapsedRealtime() - t0).toDouble()
            if (interactive) {
                val elapsed = result["elapsed_ms"].number() ?: frameWallMs
                interactiveScale = nextInteractiveScale(interactiveScale, max(elapsed, frameWallMs))
            } else {
                settledRenderedLongSide = max(width, height)
            }
            if (photo.generation == this.photo?.generation) {
                frame = Frame(bitmap, edit, interactive)
                lastKey = key
                scheduleHistogram()
                val ms = result["elapsed_ms"].number()?.roundToInt()
                status = "${width}×${height} · ${result["backend"].text() ?: ""} · $ms ms"
            }
        } catch (e: EngineDied) {
            message = Message(tr("{message}. Rendering again…", "message" to e.message), error = true)
            delay(300)
            dirty.trySend(Unit)
        } catch (e: Exception) {
            lastKey = key
            message = Message(e.message ?: tr("Render failed"), error = true)
        } finally {
            busy = false
        }
        if (this.edit != edit || dragging != interactive) dirty.trySend(Unit)
    }

    private fun readRgba(file: File, width: Int, height: Int): Bitmap {
        val bytes = file.readBytes()
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        bitmap.copyPixelsFromBuffer(ByteBuffer.wrap(bytes, 0, width * height * 4))
        return bitmap
    }

    /** The photograph turned (and flipped) as it's shown and exported. */
    fun turned(bitmap: Bitmap): Bitmap {
        if (rotation == 0 && !flip) return bitmap
        val matrix = Matrix().apply {
            if (flip) postScale(-1f, 1f)
            postRotate(90f * rotation)
        }
        return Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, matrix, true)
    }

    /** Tap-to-toggle Show Original. */
    fun toggleOriginal() {
        holdOriginal(!showingOriginal)
    }

    /** Show Original: the photograph before any film, while held. */
    fun holdOriginal(hold: Boolean) {
        showingOriginal = hold
        if (!hold || original != null) return
        val photo = photo ?: return
        viewModelScope.launch {
            val file = File(context.cacheDir, "original.rgba")
            try {
                val result = engine.call("original", buildJsonObject {
                    put("input", photo.file.path)
                    put("params", edit.params)
                    put("limit_preview", true)
                    put("preview_path", file.path)
                })
                val w = result["width"].number()!!.toInt()
                val h = result["height"].number()!!.toInt()
                val bitmap = withContext(Dispatchers.IO) { readRgba(file, w, h) }
                if (photo.generation == this@Editor.photo?.generation) original = bitmap
            } catch (e: Exception) {
                message = Message(e.message ?: tr("Couldn’t show the original"), error = true)
            }
        }
    }

    // ---- Stock previews -----------------------------------------------------

    /** Stock previews by stock id, for the edit they were made for. */
    val thumbnails = mutableStateMapOf<String, Pair<String, Bitmap>>()
    private val thumbnailJobs = mutableMapOf<String, Job>()

    /** The edit a film's or paper's tile shows: this one with that stock. */
    fun tileEdit(stock: Stock): Edit = if (stock.paper) paperEdit(edit, stock.id) else filmEdit(edit, stock.id)

    /** What a tile shows: the photograph, its crop and the tile's edit. */
    fun tileKey(stock: Stock): String? = photo?.let { listOf(it.generation, crop.rect, crop.angle, tileEdit(stock)).toString() }

    /** Asks for `stock`'s preview, behind the photograph's own renders. */
    fun wantThumbnail(stock: Stock, longSide: Int) {
        if (!stockPreviews) return
        val photo = photo ?: return
        val tile = tileEdit(stock)
        val cut = crop
        val key = tileKey(stock) ?: return
        if (thumbnails[stock.id]?.first == key || thumbnailJobs[stock.id]?.isActive == true) return
        thumbnailJobs[stock.id] = viewModelScope.launch {
            val file = File(context.cacheDir, "thumbnails/${stock.id}.rgba").apply { parentFile?.mkdirs() }
            try {
                val result = engine.call("thumbnail", buildJsonObject {
                    put("input", photo.file.path)
                    put("source_generation", photo.generation)
                    put("film", tile.film)
                    put("paper", tile.paper)
                    put("params", tile.params)
                    put("long_side", longSide.coerceIn(16, 1024))
                    put("preview_path", file.path)
                    if (!cut.isFull) put("crop", cut.json())
                }, urgent = false)
                val w = result["width"].number()!!.toInt()
                val h = result["height"].number()!!.toInt()
                val bitmap = withContext(Dispatchers.IO) { readRgba(file, w, h) }
                if (photo.generation == this@Editor.photo?.generation && stockPreviews) thumbnails[stock.id] = key to bitmap
            } catch (e: Exception) {
                Log.w(Engine.TAG, "thumbnail ${stock.id}: ${e.message}")
            }
        }
    }

    // ---- Actions ------------------------------------------------------------

    var balancing by mutableStateOf(false); private set

    /** The M/Y shifts that print a mid-grey neutral (macOS EditorModel.balancePrint). */
    fun balancePrint() {
        if (balancing) return
        val asked = edit
        viewModelScope.launch {
            balancing = true
            try {
                val r = engine.call("balance_print", buildJsonObject {
                    put("film", asked.film)
                    put("paper", asked.paper)
                    put("params", asked.params)
                })
                val m = r["m_filter_shift"].number() ?: 0.0
                val y = r["y_filter_shift"].number() ?: 0.0
                withUndo {
                    edit = edit.copy(params = edit.params.with("enlarger.m_filter_shift", m.json()).with("enlarger.y_filter_shift", y.json()))
                }
                changed()
                message = Message(tr("Print balanced: magenta {m}, yellow {y}", "m" to "%.2f".format(m), "y" to "%.2f".format(y)))
            } catch (e: Exception) {
                message = Message(tr("Balance Print failed: {message}", "message" to e.message), error = true)
            } finally {
                balancing = false
            }
        }
    }

    fun dismissMessage() {
        message = null
    }

    fun notify(text: String, error: Boolean = true) {
        message = Message(text, error)
    }

    private fun loadExportOptions(): ExportOptions {
        val longEdge = prefs.getInt("exportLongEdgePx", 0).takeIf { it > 0 }
        return ExportOptions(
            format = ExportFormat.of(prefs.getString("exportFormat", null)),
            jpegQuality = prefs.getInt("exportJpegQuality", 92).coerceIn(1, 100),
            bitDepth = if (prefs.getInt("exportBitDepth", 8) == 16) 16 else 8,
            longEdgePx = longEdge,
            colorSpace = ExportColorSpace.of(prefs.getString("exportColorSpace", null)),
            copyMetadata = prefs.getBoolean("exportCopyMetadata", true),
        )
    }

    private fun saveExportOptions(options: ExportOptions) {
        prefs.edit()
            .putString("exportFormat", options.format.id)
            .putInt("exportJpegQuality", options.jpegQuality.coerceIn(1, 100))
            .putInt("exportBitDepth", options.bitDepth)
            .putInt("exportLongEdgePx", options.longEdgePx ?: 0)
            .putString("exportColorSpace", options.colorSpace.id)
            .putBoolean("exportCopyMetadata", options.copyMetadata)
            .apply()
    }

    fun updateExportOptions(change: (ExportOptions) -> ExportOptions) {
        val next = change(exportOptions)
        exportOptions = next
        saveExportOptions(next)
    }

    fun cancelExport() {
        val cancelFile = exportCancelFile ?: return
        if (!exporting) return
        message = Message(tr("Cancelling export…"))
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                cancelFile.parentFile?.mkdirs()
                cancelFile.createNewFile()
            }
        }
    }

    /**
     * The edit at full size in Pictures/Negs: rendered again without the
     * preview's scale, then saved by the engine with the crop, flip, rotation,
     * border, resize fit, color space, and format options.
     */
    fun export(options: ExportOptions = exportOptions) {
        val photo = photo ?: return
        if (exporting) return
        if (cropSession != null) return
        commitDrag()
        val turns = rotation
        val flipped = flip
        val cut = crop
        val border = border
        viewModelScope.launch {
            exporting = true
            exportProgress = ExportProgress("decode", 0, 0)
            // A pending brightness match first: the export is what it shows.
            awaitMatch()
            val asked = edit
            val exportParams = asked.params.with("io.output_color_space", options.colorSpace.id.json())
            message = Message(photoSize?.let { (w, h) -> tr("Rendering {width}×{height} for export…", "width" to w, "height" to h) } ?: tr("Rendering for export…"))
            val dir = File(context.cacheDir, "export").apply { deleteRecursively(); mkdirs() }
            val stem = photo.name.substringBeforeLast('.')
            val name = "$stem-${asked.film}.${options.format.ext}"
            val out = File(dir, name)
            val cancelFile = File(dir, "cancel.flag")
            exportCancelFile = cancelFile
            var rendered = false
            try {
                val (w, h) = photoSize?.let { (pw, ph) -> Crop.outputSize(cut, turns, pw, ph) } ?: (0 to 0)
                engine.exclusive {
                    // Memory-bounded tiled full-resolution GPU export: keeps large
                    // RAWs compact in RAM and renders fixed-size padded tiles on
                    // GPU with two-pass global grain USM sums, EXIF, and ICC.
                    send(
                        command = "export_tiled",
                        fields = buildJsonObject {
                            put("input", photo.file.path)
                            put("film", asked.film)
                            put("paper", asked.paper)
                            put("params", exportParams)
                            put("output", out.path)
                            put("save_options", options.saveOptionsJson())
                            put("crop_after_post", true)
                            if (!cut.isFull) put("crop", cut.json())
                            put("rotate_cw", turns)
                            put("flip", flipped)
                            if (border.exported(w, h)) {
                                put("border", border.style.id)
                                put("border_options", border.options(BorderLayout.filmSeed(photo.name)))
                                put("instagram", border.instagram)
                            }
                            options.fitJson()?.let { put("fit", it) }
                            put("target_tile_pixels", memory.exportTilePixels)
                            put("max_halo", memory.exportMaxHalo)
                            put("progress", true)
                            put("cancel_path", cancelFile.path)
                        },
                        onProgress = { prog ->
                            val stage = prog["stage"].text() ?: ""
                            val done = prog["done"].number()?.toInt() ?: 0
                            val total = prog["total"].number()?.toInt() ?: 0
                            val progress = ExportProgress(stage, done, total)
                            val text = when (stage) {
                                "decode" -> tr("Decoding…")
                                "tiles", "pass1", "render" -> if (total > 0) {
                                    tr("Rendering tile {done}/{total}…", "done" to done, "total" to total)
                                } else {
                                    tr("Rendering for export…")
                                }
                                "finish", "save" -> tr("Saving…")
                                else -> null
                            }
                            viewModelScope.launch {
                                if (exporting) {
                                    exportProgress = progress
                                    if (text != null) message = Message(text)
                                }
                            }
                        },
                    )
                }
                rendered = true
                val uri = withContext(Dispatchers.IO) { publish(out, options.format.mime) }
                message = Message(tr("Saved to Pictures/Negs"), share = uri, shareMime = options.format.mime)
            } catch (e: Exception) {
                if (e.message?.contains("cancelled", ignoreCase = true) == true ||
                    e.message?.contains("canceled", ignoreCase = true) == true ||
                    cancelFile.exists()
                ) {
                    message = Message(tr("Export cancelled"))
                } else {
                    Log.w(Engine.TAG, "export ${options.format.mime}", e)
                    val text = if (rendered) {
                        tr("Rendered, but couldn’t save to Pictures/Negs: {message}", "message" to e.message)
                    } else {
                        tr("Export failed: {message}", "message" to e.message)
                    }
                    message = Message(text, error = true)
                }
            } finally {
                exporting = false
                exportProgress = null
                exportCancelFile = null
                cancelFile.delete()
                // The gallery has its copy by now, or the save failed.
                out.delete()
                // The preview's frame comes back at its own size.
                lastKey = null
                dirty.trySend(Unit)
            }
        }
    }

    /**
     * Copies the exported file into the photo library (Pictures/Negs). A copy
     * that fails takes its unfinished entry with it.
     */
    private fun publish(file: File, mime: String = "image/jpeg"): Uri {
        val values = ContentValues().apply {
            put(MediaStore.Images.Media.DISPLAY_NAME, file.name)
            put(MediaStore.Images.Media.MIME_TYPE, mime)
            put(MediaStore.Images.Media.RELATIVE_PATH, "${Environment.DIRECTORY_PICTURES}/Negs")
            put(MediaStore.Images.Media.IS_PENDING, 1)
        }
        val resolver = context.contentResolver
        val uri = resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values)
            ?: throw IOException("MediaStore gave no new entry")
        var published = false
        try {
            resolver.openOutputStream(uri)!!.use { out -> file.inputStream().use { it.copyTo(out) } }
            values.clear()
            values.put(MediaStore.Images.Media.IS_PENDING, 0)
            resolver.update(uri, values, null, null)
            published = true
        } finally {
            if (!published) runCatching { resolver.delete(uri, null, null) }
        }
        return uri
    }

    fun shareIntent(uri: Uri, mime: String = "image/jpeg"): Intent = Intent.createChooser(
        Intent(Intent.ACTION_SEND).apply {
            type = mime
            putExtra(Intent.EXTRA_STREAM, uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        },
        null,
    )

    // ---- Prep › Match camera brightness ---------------------------------------

    /**
     * The match while it's on (web/app.js `state.match`, macOS EditorModel
     * §Camera brightness): the EV it solved, the inputs it solved for, and
     * whether highlights held it back.
     */
    data class Match(val ev: Double? = null, val inputs: String? = null, val limited: Boolean = false)
    /** A failed match: for the photograph ([inputs] null) or until these inputs change. */
    data class MatchFailure(val generation: Long, val inputs: String?, val message: String)

    var match by mutableStateOf<Match?>(null); private set
    var matchFailure by mutableStateOf<MatchFailure?>(null); private set
    var matching by mutableStateOf(false); private set
    /** The photograph generation the camera reference file was made for. */
    private var referenceFor: Long? = null

    private val matchNewRaws get() = prefs.getBoolean("matchNewRaws", true)
    private fun newMatch() = if (raw && matchNewRaws) Match() else null

    /** What the match depends on: all that sets the developed brightness except the user's own. */
    private fun matchInputs(): String {
        var p = edit.params
        for (path in MATCH_IGNORES) p = p.with(path, JsonNull)
        return listOf(edit.film, edit.paper, p).toString()
    }

    private fun matchUnavailable() = matchFailure?.takeIf { it.generation == photo?.generation && it.inputs == null }?.message
    private fun matchFailedHere() = matchFailure?.let { it.generation == photo?.generation && it.inputs != null && it.inputs == matchInputs() } ?: false
    /** On, possible, and not failed for these settings. */
    fun matchActive() = match != null && raw && matchUnavailable() == null && !matchFailedHere()
    /** On and not solved for these settings: an export waits. */
    fun matchPending() = matchActive() && match!!.let { it.ev == null || it.inputs != matchInputs() }
    fun matchedEv() = if (matchActive()) match?.ev ?: 0.0 else 0.0

    /** The note under the Exposure slider. */
    fun matchNote(): String? {
        val m = match ?: return null
        if (!raw) return null
        matchUnavailable()?.let { return it }
        if (matchFailedHere()) return matchFailure?.message
        if (matchPending() || matching) return tr("Matching…")
        val ev = m.ev ?: return null
        val value = "${if (ev >= 0) "+" else "−"}${"%.2f".format(kotlin.math.abs(ev))}"
        return if (m.limited) tr("Starts at {ev} EV to match the camera, held back to protect highlights.", "ev" to value)
        else tr("Starts at {ev} EV to match the camera.", "ev" to value)
    }

    /** On: from the match, Exposure back to 0. Off: the brightness stays, all of it Exposure's. */
    fun setMatch(on: Boolean) {
        prefs.edit().putBoolean("matchNewRaws", on).apply()
        if (on == (match != null)) return
        withUndo {
            if (on) {
                match = Match()
                edit = edit.copy(params = edit.params.with("prep.exposure_ev", 0.0.json()))
            } else {
                match = null
            }
        }
        changed()
    }

    /** Prep's Exposure: the user's exposure above the match, within the engine's ±3 EV in all. */
    fun exposureOffset() = (get("prep.exposure_ev").number() ?: 0.0) - matchedEv()

    fun setExposureOffset(value: Double, interactive: Boolean) {
        val m = matchedEv()
        val offset = ((value / 0.05).roundToInt() * 0.05).coerceIn(-3 - m, 3 - m)
        set("prep.exposure_ev", (if (kotlin.math.abs(offset) < 1e-9) m else m + offset).coerceIn(-3.0, 3.0).json(), interactive)
    }

    /**
     * Solves the match when it's on and stale: the camera's own preview as
     * the reference (`brightness_reference`, once a photograph), then the
     * exposure that develops the RAW as bright (`place_exposure`). A result
     * applies only if the inputs it was solved for are still current.
     */
    private suspend fun reconcileMatch() {
        if (matching || !matchPending()) return
        val photo = photo ?: return
        val (w, h) = photoSize ?: return
        val inputs = matchInputs()
        val asked = edit
        // The solve's own exposure: Prep and the print exposure are the user's.
        val params = asked.params
            .with("prep", defaultValue("prep") ?: JsonNull)
            .with("enlarger.print_exposure", defaultValue("enlarger.print_exposure") ?: JsonNull)
        val reference = File(context.cacheDir, "camera-brightness.png")
        matching = true
        try {
            if (referenceFor != photo.generation) {
                val r = engine.call("brightness_reference", buildJsonObject {
                    put("input", photo.file.path)
                    put("reference_path", reference.path)
                    put("expected_width", w)
                    put("expected_height", h)
                })
                if (r["usable"].bool() == false) {
                    if (photo.generation == this.photo?.generation) {
                        matchFailure = MatchFailure(photo.generation, null, r["reason"].text() ?: tr("The camera preview couldn’t be read."))
                    }
                    return
                }
                referenceFor = photo.generation
            }
            val result = engine.call("place_exposure", buildJsonObject {
                put("input", photo.file.path)
                put("source_generation", photo.generation)
                put("film", asked.film)
                put("paper", asked.paper)
                put("params", params)
                put("reference_path", reference.path)
            }, timeoutMs = 45_000L)
            if (photo.generation != this.photo?.generation || match == null || matchInputs() != inputs) return
            val ev = result["exposure_ev"].number()
            Log.i(Engine.TAG, "matched camera brightness: $ev EV in ${result["elapsed_ms"].number()?.roundToInt()} ms")
            if (ev == null || !ev.isFinite() || kotlin.math.abs(ev) > 3) {
                matchFailure = MatchFailure(photo.generation, inputs, tr("No reliable brightness match with these settings."))
            } else {
                applyMatch(ev, result["highlight_limited"].bool() == true, inputs)
            }
        } catch (e: EngineDied) {
            // The render that follows starts it again; the match comes after.
            referenceFor = null
        } catch (e: Exception) {
            if (photo.generation != this.photo?.generation || matchInputs() != inputs) return
            Log.w(Engine.TAG, "no camera brightness match: ${e.message}")
            val (message, photograph) = failureReason(e.message ?: "")
            matchFailure = MatchFailure(photo.generation, if (photograph) null else inputs, message)
        } finally {
            matching = false
        }
    }

    /** A solve's answer ([EditSnapshot.matched]); not an undo step of its own. */
    private fun applyMatch(ev: Double, limited: Boolean, inputs: String) {
        val next = currentSnapshot().matched(ev, limited, inputs)
        val moved = next.edit != edit
        match = next.match
        edit = next.edit
        if (moved) changed()
    }

    /** Until a pending match is solved, for an export. */
    private suspend fun awaitMatch() {
        repeat(1200) {
            if (!matchPending() && !matching) return
            if (!matching) reconcileMatch() else delay(25)
        }
    }

    // ---- Border textures -------------------------------------------------------

    /** The texture the border draws over the photograph, by its path under the data. */
    var borderTexture by mutableStateOf<Pair<String, Bitmap>?>(null); private set
    private var textureLoading: String? = null

    /** The preset tiles' border textures, smaller than the view's, by key. */
    val tileTextures = mutableStateMapOf<String, Bitmap>()
    private val tileTexturesLoading = mutableSetOf<String>()

    /** The texture [border] on [film] needs around a `w` × `h` photograph, or null. */
    fun textureKey(w: Int, h: Int, border: BorderSettings = this.border, film: String = edit.film): String? {
        if (!border.shown(w, h)) return null
        return when (border.style) {
            BorderStyle.Film -> {
                val maxLong = (memory.previewLongSide * 3 / 4).coerceIn(768, 1600)
                BorderLayout.filmKey(w, h, BorderLayout.filmSeed(photo?.name.orEmpty()), maxLong)
            }
            BorderStyle.Strip35 -> BorderLayout.filmFormat(w, h)?.let { BorderLayout.stripPath(it, film) }
            else -> null
        }
    }

    /**
     * Loads a border's texture at about the screen's size. For 35mm strips,
     * checks the local cache first, then pre-rendered assets (backwards
     * compatibility), and otherwise asks the engine to render the strip
     * procedurally (`border_preview`).
     */
    fun wantTexture(key: String) {
        if (borderTexture?.first == key || textureLoading == key) return
        val data = dataDir ?: return
        textureLoading = key
        viewModelScope.launch {
            try {
                val bitmap = loadTexture(data, key)
                if (bitmap != null) borderTexture = key to bitmap
            } catch (e: Exception) {
                Log.w(Engine.TAG, "border texture $key: ${e.message}")
            } finally {
                if (textureLoading == key) textureLoading = null
            }
        }
    }

    /** [wantTexture] for a preset's tile, which keeps one of each it shows. */
    fun wantTileTexture(key: String) {
        if (key in tileTextures || key in tileTexturesLoading) return
        val data = dataDir ?: return
        tileTexturesLoading += key
        viewModelScope.launch {
            try {
                val full = borderTexture?.takeIf { it.first == key }?.second ?: loadTexture(data, key)
                val long = full?.let { max(it.width, it.height) } ?: return@launch
                tileTextures[key] = if (long <= TILE_TEXTURE_SIDE) full else withContext(Dispatchers.Default) {
                    Bitmap.createScaledBitmap(full, full.width * TILE_TEXTURE_SIDE / long, full.height * TILE_TEXTURE_SIDE / long, true)
                }
            } catch (e: Exception) {
                Log.w(Engine.TAG, "border texture $key: ${e.message}")
            } finally {
                tileTexturesLoading -= key
            }
        }
    }

    private suspend fun loadTexture(data: File, key: String): Bitmap? = when {
        key.startsWith("film:") -> loadFilm120Texture(key)
        key.startsWith("borders/35mm/") -> load35mmTexture(data, key)
        else -> withContext(Dispatchers.IO) { decodeDownsampled(File(data, key)) }
    }

    private suspend fun loadFilm120Texture(key: String): Bitmap? {
        val parts = key.removePrefix("film:").split(':')
        val dims = parts.getOrNull(0)?.split('x') ?: return null
        val w = dims.getOrNull(0)?.toIntOrNull() ?: return null
        val h = dims.getOrNull(1)?.toIntOrNull() ?: return null
        val seed = parts.getOrNull(1)?.toLongOrNull() ?: return null
        val cachedFile = File(context.cacheDir, "borders/film_${w}x${h}_${seed}.png")
        if (withContext(Dispatchers.IO) { cachedFile.isFile }) {
            val decoded = withContext(Dispatchers.IO) { BitmapFactory.decodeFile(cachedFile.path) }
            if (decoded != null) return decoded
            withContext(Dispatchers.IO) { cachedFile.delete() }
        }
        return runCatching {
            withContext(Dispatchers.IO) { cachedFile.parentFile?.mkdirs() }
            engine.call(
                "film_border_preview",
                buildJsonObject {
                    put("width", w)
                    put("height", h)
                    put("seed", seed)
                    put("output", cachedFile.path)
                },
                urgent = false,
            )
            withContext(Dispatchers.IO) { BitmapFactory.decodeFile(cachedFile.path) }
        }.onFailure { Log.w(Engine.TAG, "film_border_preview $key: ${it.message}") }.getOrNull()
    }

    private suspend fun load35mmTexture(data: File, key: String): Bitmap? {
        val parts = key.removePrefix("borders/35mm/").split('/')
        val format = parts.getOrNull(0) ?: return null
        val film = parts.getOrNull(1)?.removeSuffix(".png") ?: return null
        val cachedFile = File(context.cacheDir, "borders/${format}_${film}.png")
        if (withContext(Dispatchers.IO) { cachedFile.isFile }) {
            val decoded = withContext(Dispatchers.IO) { BitmapFactory.decodeFile(cachedFile.path) }
            if (decoded != null) return decoded
            withContext(Dispatchers.IO) { cachedFile.delete() }
        }
        val preRendered = File(data, key)
        if (withContext(Dispatchers.IO) { preRendered.isFile }) {
            return withContext(Dispatchers.IO) { decodeDownsampled(preRendered) }
        }
        val stripLengthMm = if (format == "full") 38.0 else 19.0
        val targetLong = (memory.previewLongSide * 3 / 4).coerceIn(768, 1600)
        val pxPerMm = (targetLong / max(stripLengthMm, 35.0)).coerceIn(16.0, 48.0)
        val generated = runCatching {
            withContext(Dispatchers.IO) { cachedFile.parentFile?.mkdirs() }
            engine.call(
                "border_preview",
                buildJsonObject {
                    put("film", film)
                    put("format", format)
                    put("px_per_mm", pxPerMm)
                    put("output", cachedFile.path)
                },
                urgent = false,
            )
            withContext(Dispatchers.IO) { BitmapFactory.decodeFile(cachedFile.path) }
        }.onFailure { Log.w(Engine.TAG, "border_preview $format/$film: ${it.message}") }.getOrNull()
        if (generated != null) return generated
        val generic = File(data, "borders/35mm/$format/generic.png")
        return withContext(Dispatchers.IO) { if (generic.isFile) decodeDownsampled(generic) else null }
    }

    private fun decodeDownsampled(file: File): Bitmap? {
        if (!file.isFile) return null
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path, bounds)
        val long = max(bounds.outWidth, bounds.outHeight)
        if (long <= 0) return null
        var sample = 1
        while (long / (sample * 2) >= memory.previewLongSide * 3 / 4) sample *= 2
        return BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = sample })
    }

    // ---- Histogram -------------------------------------------------------------

    fun chooseShowHistogram(on: Boolean) {
        showHistogram = on
        prefs.edit().putBoolean("histogram", on).apply()
        if (!on) {
            histogramJob?.cancel()
            histogram = null
        } else {
            scheduleHistogram()
        }
    }

    private fun scheduleHistogram() {
        histogramJob?.cancel()
        if (!showHistogram) {
            histogram = null
            return
        }
        val bmp = frame?.bitmap ?: run {
            histogram = null
            return
        }
        val cut = crop
        histogramJob = viewModelScope.launch {
            val computed = withContext(Dispatchers.Default) {
                runCatching { HistogramCalculator.compute(bmp, cut) }.getOrNull()
            }
            if (showHistogram && frame?.bitmap === bmp && crop == cut) {
                histogram = computed
            }
        }
    }

    // ---- LUT ---------------------------------------------------------------------

    /** A 17³ 3D LUT for live viewfinder film preview, cached per `(film, paper)`. */
    suspend fun previewLutForCurrentFilm(): Lut3D? {
        val loaded = try {
            started.await()
            catalog ?: return null
        } catch (_: Exception) {
            return null
        }
        val current = edit
        val film = current.film.ifEmpty { loaded.films.firstOrNull()?.id ?: return null }
        val paper = current.paper.ifEmpty { loaded.papers.firstOrNull()?.id ?: return null }
        val key = film to paper
        synchronized(cameraLutCache) { cameraLutCache[key] }?.let { return it }

        val temp = File(context.cacheDir, "camera_preview_${film}_${paper}.cube")
        return try {
            engine.call(
                "export_lut",
                buildJsonObject {
                    put("film", film)
                    put("paper", paper)
                    put("params", current.params)
                    put("size", 17)
                    put("output", temp.path)
                },
                urgent = false,
            )
            val parsed = withContext(Dispatchers.IO) { CubeLutParser.parse(temp.readText()) }
            synchronized(cameraLutCache) { cameraLutCache[key] = parsed }
            parsed
        } catch (e: Exception) {
            Log.w(Engine.TAG, "camera preview LUT failed for $film: ${e.message}")
            null
        } finally {
            temp.delete()
        }
    }

    /** The `.cube` name desktop suggests (File › Export LUT…). */
    fun lutName() = "${edit.film}_${edit.paper}.cube"

    /** A 33³ `.cube` of the film and paper as set, written to `uri`. */
    fun exportLut(uri: Uri) {
        val asked = edit
        viewModelScope.launch {
            val file = File(context.cacheDir, "export.cube")
            message = Message(tr("Exporting LUT…"))
            try {
                engine.call("export_lut", buildJsonObject {
                    put("film", asked.film)
                    put("paper", asked.paper)
                    put("params", asked.params)
                    put("size", 33)
                    put("output", file.path)
                })
                withContext(Dispatchers.IO) {
                    context.contentResolver.openOutputStream(uri, "wt")!!.use { out -> file.inputStream().use { it.copyTo(out) } }
                }
                message = Message(tr("LUT exported"))
            } catch (e: Exception) {
                message = Message(tr("Couldn’t export the LUT: {message}", "message" to e.message), error = true)
            } finally {
                file.delete()
            }
        }
    }

    // ---- Favourites ----------------------------------------------------------------

    /** Starred films and papers, in the order starred (web/app.js favorites). */
    var favoriteFilms by mutableStateOf(readFavorites("favoriteFilms", DEFAULT_FAVORITE_FILMS)); private set
    var favoritePapers by mutableStateOf(readFavorites("favoritePapers", emptyList())); private set

    private fun readFavorites(key: String, defaults: List<String>): List<String> =
        prefs.getString(key, null)?.split(',')?.filter { it.isNotEmpty() } ?: defaults

    fun isFavorite(stock: Stock) = stock.id in (if (stock.paper) favoritePapers else favoriteFilms)

    fun toggleFavorite(stock: Stock) {
        val list = if (stock.paper) favoritePapers else favoriteFilms
        val next = if (stock.id in list) list - stock.id else list + stock.id
        if (stock.paper) favoritePapers = next else favoriteFilms = next
        prefs.edit().putString(if (stock.paper) "favoritePapers" else "favoriteFilms", next.joinToString(",")).apply()
    }

    // ---- Settings ------------------------------------------------------------------

    /**
     * Settings › Fotufilm films (web `fotufilmFilms`): which Fotufilm ports the
     * Stock tab lists, "all", "datasheets" (not those modelled from sample
     * photographs) or "off". Only the lists: an edit or preset keeps its film.
     */
    var fotufilmFilms by mutableStateOf(prefs.getString("fotufilmFilms", "all").takeIf { it in FOTUFILM_FILMS } ?: "all"); private set
    /** Settings › Show Negs-built films (web `showNegsBuilt`): on by default; off, they stay out of the lists. */
    var showNegsBuilt by mutableStateOf(prefs.getBoolean("showNegsBuiltFilms", true)); private set

    fun chooseFotufilmFilms(choice: String) {
        if (choice !in FOTUFILM_FILMS) return
        fotufilmFilms = choice
        prefs.edit().putString("fotufilmFilms", choice).apply()
    }

    fun chooseShowNegsBuilt(on: Boolean) {
        showNegsBuilt = on
        prefs.edit().putBoolean("showNegsBuiltFilms", on).apply()
    }

    /**
     * Settings › Film and paper previews (web `stockPreviews`): the Stock tab
     * shows each film and paper on the photograph, or, off, lists them by
     * name, and the engine lets go of what the previews kept.
     */
    var stockPreviews by mutableStateOf(prefs.getBoolean("stockPreviews", true)); private set

    fun chooseStockPreviews(on: Boolean) {
        stockPreviews = on
        prefs.edit().putBoolean("stockPreviews", on).apply()
        if (on || !::engine.isInitialized) return
        // A preview under way finishes, and isn't kept.
        thumbnails.clear()
        viewModelScope.launch {
            try {
                engine.call("release_thumbnails", urgent = false)
            } catch (e: Exception) {
                Log.w(Engine.TAG, "release_thumbnails: ${e.message}")
            }
        }
    }

    // ---- Presets -------------------------------------------------------------------

    /*
     * The presets in the app's folder (macOS Presets pane, docs/presets-design.md):
     * Python spektrafilm GUI-state files, in desktop's format and the web's
     * links. Applying one sets the film, paper and Lab settings (or just what
     * it says it includes, with its border); the crop, rotation and Post stay
     * (presets::KEPT).
     */
    private val presetLibrary by lazy { PresetLibrary(File(context.filesDir, "presets")) }
    /** One change to the folder at a time. */
    private val presetLock = Mutex()
    var presets by mutableStateOf<List<PresetFile>>(emptyList()); private set
    /** What the engine made of each file, as listed. */
    val presetStatus = mutableStateMapOf<PresetFile, PresetStatus>()
    /** The name key of the preset applied or saved last: its tile is ringed. */
    var appliedPreset by mutableStateOf<String?>(null); private set
    /** Counts requests to show the Presets tab (a preset arrived from another app). */
    var presetsShown by mutableStateOf(0); private set

    val canChangePresets get() = catalog != null && cropSession == null && !exporting

    /** Lists the folder again and asks the engine about files it hasn't read. */
    private suspend fun reloadPresets() {
        val listed = try {
            withContext(Dispatchers.IO) { presetLibrary.list() }
        } catch (e: Exception) {
            message = Message(tr("Couldn’t list the presets: {message}", "message" to e.message), error = true)
            emptyList()
        }
        presets = listed
        (presetStatus.keys - listed.toSet()).forEach { presetStatus.remove(it) }
        val paths = listed.map { it.file.path }.toSet()
        (presetThumbnails.keys - paths).forEach { presetThumbnails.remove(it) }
        for (preset in listed) {
            if (presetStatus[preset] != null) continue
            presetStatus[preset] = try {
                val text = withContext(Dispatchers.IO) { PresetLibrary.text(presetLibrary.read(preset)) }
                validate(text)
            } catch (e: Exception) {
                PresetStatus.Invalid(e.message ?: e.toString())
            }
        }
    }

    /** What the engine reads in preset [text]; throws if it can't be used here. */
    private suspend fun validate(text: String): PresetStatus.Valid {
        val r = engine.call("preset_import", buildJsonObject { put("text", text) }, urgent = false)
        val status = PresetStatus.Valid.of(r, text)
        requireStocks(status.film, status.paper)
        return status
    }

    private fun requireStocks(vararg ids: String?) {
        if (ids.filterNotNull().any { catalog?.stock(it) == null }) {
            throw PresetError(tr("This version of Negs doesn’t have the preset’s film or paper."))
        }
    }

    /**
     * The film, paper and Lab settings of [preset] (macOS EditorModel.applyPreset),
     * and its Prep sliders and CAT16 when the file has them; of one saved from
     * a choice of settings, only those, and its border. The engine keeps the
     * rest from the film, paper and params it's given; asked again if they
     * changed while it answered.
     */
    fun applyPreset(preset: PresetFile) {
        if (!canChangePresets) return
        val status = presetStatus[preset] as? PresetStatus.Valid ?: return
        viewModelScope.launch {
            try {
                repeat(3) {
                    val snapshot = edit
                    val r = engine.call("preset_import", buildJsonObject {
                        put("text", status.text)
                        put("params", snapshot.params)
                        put("film", snapshot.film)
                        put("paper", snapshot.paper)
                    })
                    if (edit != snapshot) return@repeat
                    // A crop or an export may have begun while it answered.
                    if (!canChangePresets) return@launch
                    val next = status.applied(currentSnapshot(), r)
                    requireStocks(next.edit.film, next.edit.paper)
                    withUndo {
                        edit = next.edit
                        border = next.border
                    }
                    // A border alone is only saved: nothing develops again.
                    if (next.edit != snapshot) changed() else scheduleSaveSession()
                    appliedPreset = PresetName.key(preset.name)
                    message = Message(tr("Applied “{name}”.", "name" to preset.name))
                    return@launch
                }
            } catch (e: Exception) {
                message = Message(tr("Couldn’t apply “{name}”: {message}", "name" to preset.name, "message" to e.message), error = true)
                reloadPresets()
            }
        }
    }

    /** The name a new preset starts with: the film's, made unique. */
    fun suggestedPresetName(): String =
        PresetName.unique(PresetName.from(catalog?.stock(edit.film)?.name ?: edit.film), presets.map { PresetName.key(it.name) }.toSet())

    /** Why [name] can't name a new preset (or [renaming] renamed), or null. */
    fun presetNameProblem(name: String, renaming: PresetFile? = null): String? =
        PresetName.problem(name) ?: name.takeIf { n ->
            presets.any { it != renaming && PresetName.key(it.name) == PresetName.key(n) }
        }?.let { tr("A preset named “{name}” already exists.", "name" to it) }

    /** A save of the New Preset sheet: under way, done, or refused. */
    sealed interface PresetSave {
        data object Running : PresetSave
        data object Done : PresetSave
        data class Failed(val reason: String) : PresetSave
    }

    var presetSave by mutableStateOf<PresetSave?>(null); private set
    private var presetSaveJob: Job? = null

    /** The sheet as New preset opens it, on a copy of the edit and border as they are now. */
    fun openPresetSheet(): PresetSheet? {
        val catalog = catalog ?: return null
        if (!canChangePresets) return null
        endPresetSave()
        val remembered = PresetSheet.decodeGroups(prefs.getString(PresetSheet.GROUPS_PREF, null))
        return PresetSheet.open(suggestedPresetName(), edit, border, catalog, remembered)
    }

    /**
     * Saves what [sheet] has ticked, of the settings it was opened on, under
     * its name. The answer is in [presetSave]. Ignored while one is under way.
     */
    fun savePreset(sheet: PresetSheet) {
        val name = sheet.name.trim()
        if (presetSave == PresetSave.Running || !sheet.canSave || PresetName.problem(name) != null) return
        presetSave = PresetSave.Running
        presetSaveJob = viewModelScope.launch {
            try {
                // The sheet can be back before the engine, after Android ended the app.
                started.await()
                val request = sheet.exportRequest()
                suspend fun export() = engine.call("preset_export", request, timeoutMs = 45_000L)
                // The engine may have been ending as it was asked: once more.
                val r = try { export() } catch (e: EngineDied) { export() }
                val text = r["text"].text()!!
                // From here the file is written: Cancel is too late.
                withContext(NonCancellable) {
                    val file = presetLock.withLock {
                        withContext(Dispatchers.IO) {
                            if (presetLibrary.list().any { PresetName.key(it.name) == PresetName.key(name) }) {
                                throw PresetError(tr("A preset named “{name}” already exists.", "name" to name))
                            }
                            presetLibrary.add(text.toByteArray(), name)
                        }
                    }
                    prefs.edit().putString(PresetSheet.GROUPS_PREF, PresetSheet.encodeGroups(sheet.remembered())).apply()
                    // The edit's settings are this preset's: it's the one ringed.
                    appliedPreset = PresetName.key(file.name)
                    message = Message(tr("Saved “{name}”", "name" to file.name))
                    presetSave = PresetSave.Done
                    reloadPresets()
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: PresetError) {
                presetSave = PresetSave.Failed(e.message.orEmpty())
            } catch (e: Exception) {
                presetSave = PresetSave.Failed(tr("Couldn’t save the preset: {message}", "message" to e.message))
            }
        }
    }

    /** The sheet is closed, or has read the answer. */
    fun endPresetSave() {
        presetSaveJob?.cancel()
        presetSaveJob = null
        presetSave = null
    }

    fun renamePreset(preset: PresetFile, name: String) {
        viewModelScope.launch {
            try {
                val renamed = presetLock.withLock { withContext(Dispatchers.IO) { presetLibrary.rename(preset, name) } }
                // The same file: what's known about it moves with it.
                presetStatus.remove(preset)?.let { presetStatus[renamed] = it }
                presetThumbnails.remove(preset.file.path)?.let { presetThumbnails[renamed.file.path] = it }
                if (appliedPreset == PresetName.key(preset.name)) appliedPreset = PresetName.key(renamed.name)
            } catch (e: Exception) {
                message = Message(tr("Couldn’t rename “{name}”: {message}", "name" to preset.name, "message" to e.message), error = true)
            }
            reloadPresets()
        }
    }

    fun deletePreset(preset: PresetFile) {
        viewModelScope.launch {
            try {
                presetLock.withLock { withContext(Dispatchers.IO) { presetLibrary.delete(preset) } }
                if (appliedPreset == PresetName.key(preset.name)) appliedPreset = null
                message = Message(tr("Deleted “{name}”", "name" to preset.name))
            } catch (e: Exception) {
                message = Message(tr("Couldn’t delete “{name}”: {message}", "name" to preset.name, "message" to e.message), error = true)
            }
            reloadPresets()
        }
    }

    /** Moves [preset] [by] places in the list, and remembers the order. */
    fun movePreset(preset: PresetFile, by: Int) {
        val list = presets.toMutableList()
        val from = list.indexOf(preset)
        if (from < 0) return
        val to = (from + by).coerceIn(0, list.lastIndex)
        if (to == from) return
        list.add(to, list.removeAt(from))
        presets = list
        viewModelScope.launch {
            try {
                presetLock.withLock { withContext(Dispatchers.IO) { presetLibrary.setOrder(list) } }
            } catch (e: Exception) {
                message = Message(tr("Couldn’t save the order: {message}", "message" to e.message), error = true)
                reloadPresets()
            }
        }
    }

    /**
     * Copies each file the engine reads into the presets, under its own
     * name ("name 2"… if taken), and says which it refused.
     */
    fun importPresets(uris: List<Uri>) {
        if (uris.isEmpty()) return
        presetsShown++
        viewModelScope.launch {
            started.await()
            val failures = mutableListOf<String>()
            val added = mutableListOf<String>()
            for (uri in uris) {
                val fileName = withContext(Dispatchers.IO) { runCatching { displayName(uri) }.getOrNull() } ?: "Preset.json"
                try {
                    val data = withContext(Dispatchers.IO) { readLimited(uri) }
                    validate(PresetLibrary.text(data))
                    val file = presetLock.withLock {
                        withContext(Dispatchers.IO) { presetLibrary.add(data, PresetName.from(PresetName.stem(fileName))) }
                    }
                    added += file.name
                } catch (e: Exception) {
                    failures += "$fileName: ${e.message}"
                }
            }
            reloadPresets()
            message = when {
                failures.isEmpty() -> Message(
                    if (added.size == 1) tr("Added “{name}” to the presets", "name" to added[0]) else tr("Added {n} presets", "n" to added.size),
                )
                added.isEmpty() -> Message(
                    (if (failures.size == 1) tr("Couldn’t import {failures}") else tr("No presets were imported. {failures}"))
                        .replace("{failures}", failures.joinToString("\n")),
                    error = true,
                )
                else -> Message(tr("Added {n} presets. Not imported: {failures}", "n" to added.size).replace("{failures}", failures.joinToString("\n")), error = true)
            }
        }
    }

    /** A preset link shared to Negs (web/presets.js links); false if [text] has none. */
    fun importPresetLink(text: String): Boolean {
        val value = PresetLink.find(text) ?: return false
        presetsShown++
        viewModelScope.launch {
            started.await()
            try {
                val (name, preset) = PresetLink.decode(value)
                validate(preset)
                val file = presetLock.withLock { withContext(Dispatchers.IO) { presetLibrary.add(preset.toByteArray(), name) } }
                reloadPresets()
                message = Message(tr("Added “{name}” to the presets", "name" to file.name))
            } catch (e: Exception) {
                message = Message(tr("Couldn’t add the preset: {message}", "message" to e.message), error = true)
            }
        }
        return true
    }

    /** A file's bytes, if it's small enough to be a preset. */
    private fun readLimited(uri: Uri): ByteArray {
        context.contentResolver.openInputStream(uri)!!.use { input ->
            val out = java.io.ByteArrayOutputStream()
            val buffer = ByteArray(1 shl 16)
            while (true) {
                val n = input.read(buffer)
                if (n < 0) break
                out.write(buffer, 0, n)
                if (out.size() > PresetLibrary.MAX_FILE_BYTES) throw PresetError(tr("The file is too large to be a preset."))
            }
            return out.toByteArray()
        }
    }

    /**
     * Shares [preset] as its file, with a link that opens it in the web app,
     * through [launch] (the activity's startActivity).
     */
    fun sharePreset(preset: PresetFile, launch: (Intent) -> Unit) {
        viewModelScope.launch {
            try {
                val (file, link) = withContext(Dispatchers.IO) {
                    val data = presetLibrary.read(preset)
                    val dir = File(context.cacheDir, "shared").apply { deleteRecursively(); mkdirs() }
                    val file = File(dir, "${preset.name}.json").apply { writeBytes(data) }
                    file to PresetLink.encode(preset.name, PresetLibrary.text(data))
                }
                val uri = androidx.core.content.FileProvider.getUriForFile(context, "${context.packageName}.files", file)
                val send = Intent(Intent.ACTION_SEND).apply {
                    type = "application/json"
                    putExtra(Intent.EXTRA_STREAM, uri)
                    putExtra(Intent.EXTRA_SUBJECT, preset.name)
                    if (link != null) putExtra(Intent.EXTRA_TEXT, link)
                    clipData = android.content.ClipData.newRawUri(preset.name, uri)
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                }
                launch(Intent.createChooser(send, tr("Share “{name}”", "name" to preset.name)))
            } catch (e: Exception) {
                message = Message(tr("Couldn’t share “{name}”: {message}", "name" to preset.name, "message" to e.message), error = true)
                reloadPresets()
            }
        }
    }

    /** Writes [preset]'s file to [uri] (Save as file…). */
    fun savePresetFile(preset: PresetFile, uri: Uri) {
        viewModelScope.launch {
            try {
                withContext(Dispatchers.IO) {
                    val data = presetLibrary.read(preset)
                    context.contentResolver.openOutputStream(uri, "wt")!!.use { it.write(data) }
                }
                message = Message(tr("Saved “{name}”", "name" to "${preset.name}.json"))
            } catch (e: Exception) {
                message = Message(tr("Couldn’t save “{name}”: {message}", "name" to preset.name, "message" to e.message), error = true)
            }
        }
    }

    /** Preset previews by file path, for the key they were made for. */
    val presetThumbnails = mutableStateMapOf<String, Pair<String, Bitmap>>()
    private val presetThumbnailJobs = mutableMapOf<String, Job>()

    /** What a preset's tile shows: the photograph, its crop, what of the edit shows through the preset, and the preset. */
    fun presetTileKey(preset: PresetFile): String? {
        val photo = photo ?: return null
        val status = presetStatus[preset] as? PresetStatus.Valid ?: return null
        // The border isn't in it: the engine's thumbnail doesn't draw one.
        val shown = status.shownThrough(edit) { catalog?.stock(it)?.positive == true }
        return listOf(photo.generation, crop.rect, crop.angle, shown, status.text.length, status.text.hashCode()).toString()
    }

    /** Asks for [preset]'s preview: the photograph developed through it, behind the photograph's own renders. */
    fun wantPresetThumbnail(preset: PresetFile, longSide: Int) {
        val photo = photo ?: return
        val status = presetStatus[preset] as? PresetStatus.Valid ?: return
        val key = presetTileKey(preset) ?: return
        val path = preset.file.path
        if (presetThumbnails[path]?.first == key || presetThumbnailJobs[path]?.isActive == true) return
        val base = edit
        val cut = crop
        presetThumbnailJobs[path] = viewModelScope.launch {
            val file = File(context.cacheDir, "thumbnails/preset-${Integer.toHexString(path.hashCode())}.rgba").apply { parentFile?.mkdirs() }
            try {
                val result = engine.call("thumbnail", buildJsonObject {
                    put("input", photo.file.path)
                    put("source_generation", photo.generation)
                    put("film", base.film)
                    put("paper", base.paper)
                    put("params", base.params)
                    put("preset", status.text)
                    put("long_side", longSide.coerceIn(16, 1024))
                    put("preview_path", file.path)
                    if (!cut.isFull) put("crop", cut.json())
                }, urgent = false)
                val w = result["width"].number()!!.toInt()
                val h = result["height"].number()!!.toInt()
                val bitmap = withContext(Dispatchers.IO) { readRgba(file, w, h) }
                if (photo.generation == this@Editor.photo?.generation) presetThumbnails[path] = key to bitmap
            } catch (e: Exception) {
                Log.w(Engine.TAG, "preset thumbnail ${preset.name}: ${e.message}")
            }
        }
    }

    // ---- Memory -------------------------------------------------------------

    /**
     * Android asks for memory back: the stock previews' caches go first, the
     * kept film sides next; out of sight for good, the engine ends and the
     * next render starts it again.
     */
    fun trimMemory(level: Int) {
        if (level >= ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN && photo != null) {
            flushSaveSession()
        }
        if (!::engine.isInitialized) return
        viewModelScope.launch {
            try {
                if (level >= ComponentCallbacks2.TRIM_MEMORY_BACKGROUND) {
                    Log.i(Engine.TAG, "trim $level: stopping the engine")
                    engine.stop()
                    lastKey = null
                    return@launch
                }
                // Running low (before Android 14) or out of sight: the
                // engine's caches go; the tiles' bitmaps are small and stay,
                // unless memory is short while the editor is in use.
                if (level < ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN) {
                    thumbnails.clear()
                    presetThumbnails.clear()
                }
                // The border's texture loads again when it shows.
                borderTexture = null
                tileTextures.clear()
                engine.call("release_thumbnails", urgent = false)
                engine.call("release_film_cache", urgent = false)
            } catch (e: Exception) {
                Log.w(Engine.TAG, "trim: ${e.message}")
            }
        }
    }

    /** Back in sight after the engine ended: render the photograph again. */
    fun resumed() {
        if (photo != null && frame != null && lastKey == null) dirty.trySend(Unit)
    }

    override fun onCleared() {
        if (::engine.isInitialized) engine.stop()
    }

    companion object {
        const val BUDGET_MS = 90.0
        const val MIN_INTERACTIVE_SCALE = 0.15
        const val MIN_INTERACTIVE_SIDE = 256
        /** A preset tile is at most this wide, its border's texture too. */
        const val TILE_TEXTURE_SIDE = 640

        /** Adaptive interactive slider scale step (web/app.js). */
        fun nextInteractiveScale(current: Double, elapsedMs: Double): Double =
            (current * sqrt(BUDGET_MS / max(elapsedMs, 1.0))).coerceIn(MIN_INTERACTIVE_SCALE, 1.0)

        val FOTUFILM_FILMS = listOf("all", "datasheets", "off")
        val DEFAULT_FAVORITE_FILMS = listOf("kodak_gold_200", "kodak_portra_400", "kodak_ektar_100", "fujifilm_c200")

        /** Settings that can't change how bright the photograph develops, or are the user's own. */
        val MATCH_IGNORES = listOf(
            "prep", "enlarger.print_exposure", "post", "vignette", "film_render.grain", "io.rotate_cw", "io.flip", "io.crop",
            "io.crop_center", "io.crop_size", "io.output_color_space", "io.output_cctf_encoding", "settings.serial_grain",
        )

        /**
         * The note for a failed solve, and whether it holds for the
         * photograph (spektrafilm-io brightness::failure_reason): the
         * engine's reasons are worded for logs.
         */
        fun failureReason(reason: String): Pair<String, Boolean> = when {
            "midtone quantiles" in reason -> tr("The camera preview is too dark or too bright to match.") to true
            "±3 EV" in reason -> tr("Matching would take more than ±3 EV.") to false
            else -> tr("No reliable brightness match with these settings.") to false
        }
    }
}
