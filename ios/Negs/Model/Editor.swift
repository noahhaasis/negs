import Foundation
import CoreGraphics
import Observation
import Photos
import UIKit

/// The photograph being edited: a copy of the picked file in Application Support.
struct Photo: Equatable {
    let name: String
    let url: URL
    let generation: Int
}

/// What the film, paper and params make; rotation and the border are finishing.
struct Edit: Hashable {
    var film: String
    var paper: String
    var params: JSON
}

/// A frame on screen: the developed photograph.
struct Frame {
    let image: CGImage
    let edit: Edit
    let interactive: Bool
}

/// All the user can edit, for undo and redo.
struct EditSnapshot: Equatable {
    var edit: Edit
    var crop: CropSettings
    var rotation: Int
    var flip: Bool
    var border: BorderSettings
    var match: Editor.Match?
}

struct Message: Identifiable, Equatable {
    let id = UUID()
    let text: String
    var error = false
    /// An exported file to share or save.
    var file: URL? = nil
    var cancellable = false
}

/// The editor (Android Editor.kt, web/app.js), one photograph at a time: the
/// edit as desktop keeps it (the film, the paper and a complete RuntimeParams
/// from the engine's defaults), rendered as it changes, newest first, and
/// exported.
@MainActor
@Observable
final class Editor {
    private(set) var catalog: Catalog?
    private(set) var startupError: String?
    private(set) var photo: Photo?
    private(set) var edit = Edit(film: "", paper: "", params: .object([:]))
    private(set) var border = BorderSettings()
    /// Clockwise quarter turns, applied when shown and exported.
    private(set) var rotation = 0
    /// Mirrored left to right after the crop, before the turn.
    private(set) var flip = false
    /// Applied when shown and exported; the whole frame always develops.
    private(set) var crop = CropSettings()
    /// A crop under way: the photograph shows whole, with the crop's controls.
    private(set) var cropSession: CropSession?
    private(set) var frame: Frame?
    private(set) var original: CGImage?
    private(set) var showingOriginal = false
    private(set) var busy = false
    private(set) var status = ""
    var message: Message?
    private(set) var exporting = false
    private(set) var exportProgress: (done: Int, total: Int)?
    private(set) var canUndo = false
    private(set) var canRedo = false
    /// The photograph's size as decoded, once the engine has read it.
    private(set) var photoSize: (Int, Int)?
    /// A camera RAW: Prep's white balance and brightness match apply.
    private(set) var raw = false
    var stockQuery = ""

    var advanced = Prefs.bool("advanced", false) { didSet { Prefs.set("advanced", advanced) } }
    var stockPreviews = Prefs.bool("stockPreviews", true) {
        didSet {
            Prefs.set("stockPreviews", stockPreviews)
            if !stockPreviews {
                thumbnails = [:]
                Task { _ = try? await engine?.call("release_thumbnails", urgent: false) }
            }
        }
    }
    var fotufilmFilms = Prefs.string("fotufilmFilms", "all") { didSet { Prefs.set("fotufilmFilms", fotufilmFilms) } }
    var showNegsBuilt = Prefs.bool("showNegsBuiltFilms", true) { didSet { Prefs.set("showNegsBuiltFilms", showNegsBuilt) } }
    var exportOptions = Prefs.decode("exportOptions", as: ExportOptions.self) ?? ExportOptions() {
        didSet { Prefs.encode("exportOptions", exportOptions) }
    }
    private(set) var favoriteFilms = Prefs.string("favoriteFilms", "kodak_gold_200,kodak_portra_400,kodak_ektar_100,fujifilm_c200")
        .split(separator: ",").map(String.init)
    private(set) var favoritePapers = Prefs.string("favoritePapers", "").split(separator: ",").map(String.init)

    @ObservationIgnored private(set) var engine: Engine?
    @ObservationIgnored private(set) var policy: MemoryPolicy?
    @ObservationIgnored private var undoPast: [EditSnapshot] = []
    @ObservationIgnored private var undoFuture: [EditSnapshot] = []
    @ObservationIgnored private var dragBase: EditSnapshot?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var dragging = false
    @ObservationIgnored private var lastKey: String?
    @ObservationIgnored private var dimensions: (Int, Int)?
    /// The interactive frame's scale of the settled size, aiming at `budgetMS`.
    @ObservationIgnored private var interactiveScale = 0.5
    @ObservationIgnored private var viewport: (Double, Double)?
    @ObservationIgnored private var viewportZoom = 1.0
    @ObservationIgnored private var settledRenderedLongSide = 0
    @ObservationIgnored private var settleTask: Task<Void, Never>?
    @ObservationIgnored private var saveTask: Task<Void, Never>?
    @ObservationIgnored private var dirty: AsyncStream<Void>.Continuation?
    @ObservationIgnored private var exportCancel: URL?
    @ObservationIgnored private var started = false
    @ObservationIgnored private var openedExplicitly = false

    // Presets (EditorPresets.swift): the folder's files, what the engine
    // made of each, and their previews.
    @ObservationIgnored let presetLibrary = PresetLibrary(folder: Storage.support.appendingPathComponent("presets"))
    var presetsBusy = false
    var presets: [PresetFile] = []
    var presetStatus: [PresetFile: PresetStatus] = [:]
    /// The name key of the preset applied or saved last: its tile is ringed.
    var appliedPreset: String?
    var presetThumbnails: [URL: (key: String, image: CGImage)] = [:]
    @ObservationIgnored var presetThumbnailJobs: Set<URL> = []

    static let budgetMS = 90.0
    static let minInteractiveSide = 256

    // MARK: Starting

    /// Measures the memory policy, starts the engine and reads the catalog;
    /// then renders whatever changes, newest first, until the app ends.
    func start(screenLongSide: Int) async {
        guard !started else { return }
        started = true
        let policy = MemoryPolicy.measure(screenLongSide: screenLongSide)
        policy.apply()
        self.policy = policy
        let (stream, continuation) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        dirty = continuation
        do {
            status = tr("Starting the engine…")
            let data = Bundle.main.resourceURL!.appendingPathComponent("data")
            let engine = try Engine(dataDirectory: data)
            self.engine = engine
            let loaded = try Catalog(try await engine.call("catalog"))
            catalog = loaded
            edit = filmEdit(Edit(film: "", paper: "kodak_portra_endura", params: loaded.defaults), "kodak_portra_400")
            status = ""
            if !openedExplicitly && photo == nil { restoreSession(loaded) }
            Task { await reloadPresets() }
        } catch {
            startupError = error.localizedDescription
            return
        }
        for await _ in stream {
            await render()
            // A settled frame of this edit: the brightness match, if it's due.
            if !dragging, frame?.edit == edit, cropSession == nil { await reconcileMatch() }
        }
    }

    private func markDirty() { dirty?.yield() }

    // MARK: Undo and the session

    private var snapshot: EditSnapshot {
        EditSnapshot(edit: edit, crop: crop, rotation: rotation, flip: flip, border: border, match: match)
    }

    private func syncUndo() {
        canUndo = !undoPast.isEmpty
        canRedo = !undoFuture.isEmpty
    }

    private func record(_ before: EditSnapshot) {
        guard undoPast.last != before else { return }
        undoFuture.removeAll()
        undoPast.append(before)
        if undoPast.count > 50 { undoPast.removeFirst() }
        syncUndo()
    }

    private func commitDrag() {
        guard let base = dragBase else { return }
        dragBase = nil
        if base != snapshot { record(base) }
    }

    private func withUndo(_ mutate: () -> Void) {
        commitDrag()
        let before = snapshot
        mutate()
        if snapshot != before { record(before) }
    }

    private func resetUndo() {
        undoPast.removeAll()
        undoFuture.removeAll()
        syncUndo()
    }

    func undo() {
        guard cropSession == nil, !exporting else { return }
        commitDrag()
        guard let previous = undoPast.popLast() else { return }
        undoFuture.append(snapshot)
        apply(previous)
    }

    func redo() {
        guard cropSession == nil, !exporting else { return }
        commitDrag()
        guard let next = undoFuture.popLast() else { return }
        undoPast.append(snapshot)
        apply(next)
    }

    private func apply(_ s: EditSnapshot) {
        let editChanged = edit != s.edit
        edit = s.edit; crop = s.crop; rotation = s.rotation; flip = s.flip; border = s.border; match = s.match
        syncUndo()
        if editChanged { changed() } else { scheduleSave() }
    }

    private func scheduleSave() {
        guard photo != nil else { return }
        saveTask?.cancel()
        saveTask = Task {
            try? await Task.sleep(for: .milliseconds(300))
            guard !Task.isCancelled else { return }
            saveNow()
        }
    }

    /// Writes the session now (the app is going to the background).
    func saveNow() {
        guard let photo else { return }
        let saved = SavedSession(photoPath: SavedSession.relative(photo.url), photoName: photo.name, raw: raw, film: edit.film, paper: edit.paper,
                                 params: edit.params, crop: crop, rotation: rotation, flip: flip, border: border,
                                 matchEnabled: match != nil, matchOffset: exposureOffset)
        try? saved.save()
    }

    private func restoreSession(_ loaded: Catalog) {
        guard let saved = SavedSession.load(), FileManager.default.fileExists(atPath: saved.photoURL.path) else { return }
        var params = JSON.merged(loaded.defaults, saved.params)
        switch params.at("settings.rgb_to_raw_method")?.text {
        case "arctic2026alpha02": params = params.with("settings.rgb_to_raw_method", "arctic2026beta04")
        case "athanor2026beta1", "athanor2026beta2", "athanor2026beta2_1": params = params.with("settings.rgb_to_raw_method", "athanor2027")
        default: break
        }
        if saved.matchEnabled && saved.raw {
            params = params.with("prep.exposure_ev", .number(min(max(saved.matchOffset, -3), 3)))
        }
        generation += 1
        photo = Photo(name: saved.photoName, url: saved.photoURL, generation: generation)
        raw = saved.raw
        edit = Edit(film: loaded.stock(saved.film) != nil ? saved.film : edit.film,
                    paper: loaded.stock(saved.paper) != nil ? saved.paper : edit.paper, params: params)
        crop = saved.crop
        rotation = Crop.turns(saved.rotation)
        flip = saved.flip
        border = saved.border
        match = saved.matchEnabled && saved.raw ? Match() : nil
        forgetPhotoState()
        status = tr("Developing {name}…", ["name": saved.photoName])
        markDirty()
    }

    private func forgetPhotoState() {
        matchFailure = nil
        referenceFor = nil
        frame = nil
        original = nil
        showingOriginal = false
        photoSize = nil
        dimensions = nil
        settledRenderedLongSide = 0
        viewportZoom = 1
        cropSession = nil
        lastKey = nil
        dragBase = nil
        thumbnails = [:]
        resetUndo()
    }

    // MARK: The edit

    func get(_ path: String) -> JSON? { edit.params.at(path) }
    func defaultValue(_ path: String) -> JSON? { catalog?.defaults.at(path) }
    func isModified(_ path: String) -> Bool { !JSON.same(get(path), defaultValue(path)) }
    var currentFilm: Stock? { catalog?.stock(edit.film) }
    var currentPaper: Stock? { catalog?.stock(edit.paper) }
    var filmIsBW: Bool { currentFilm?.bw ?? false }
    var scanFilm: Bool { self.get("io.scan_film")?.bool == true }

    /// `interactive`: a slider is moving; `settle()` follows when it stops.
    func set(_ path: String, _ value: JSON, interactive: Bool = false) {
        if interactive {
            if dragBase == nil { dragBase = snapshot }
            edit.params = edit.params.with(path, value)
        } else {
            withUndo { edit.params = edit.params.with(path, value) }
        }
        changed(interactive: interactive)
    }

    private func changed(interactive: Bool = false) {
        dragging = interactive
        settleTask?.cancel()
        if interactive {
            // Settle even if a drag ends without its end (web/app.js settleTimer).
            settleTask = Task {
                try? await Task.sleep(for: .milliseconds(250))
                if !Task.isCancelled, dragging { settle() }
            }
        }
        scheduleSave()
        markDirty()
    }

    /// Replaces the film, paper and settings (a preset), as one undo step.
    func replaceEdit(_ new: Edit) {
        withUndo { edit = new }
        changed()
    }

    /// A slider's drag ended: the settled frame follows.
    func settle() {
        settleTask?.cancel()
        dragging = false
        commitDrag()
        scheduleSave()
        markDirty()
    }

    /// The photo's area on screen in pixels, and its zoom.
    func updateViewport(width: Double, height: Double, zoom: Double = 1) {
        guard width > 0, height > 0 else { return }
        let z = min(max(zoom, 1), 8)
        if let v = viewport, abs(v.0 - width) < 1, abs(v.1 - height) < 1, abs(viewportZoom - z) < 0.01 { return }
        viewport = (width, height)
        viewportZoom = z
        guard let dims = dimensions, photo != nil, !dragging, cropSession == nil else { return }
        let want = settledLongSide(dims.0, dims.1)
        if want > settledRenderedLongSide + 8 || (z <= 1.01 && settledRenderedLongSide > 0 && abs(want - settledRenderedLongSide) > 64) {
            markDirty()
        }
    }

    /// The settled preview's long side in photograph pixels: the fitted
    /// viewport at its zoom, within the memory policy's preview cap.
    func settledLongSide(_ pw: Int, _ ph: Int) -> Int {
        let long = Double(max(max(pw, ph), 1)), short = Double(max(min(pw, ph), 1))
        let (ow, oh) = Crop.outputSize(crop, rotation, pw, ph)
        let fitted: Double
        if let v = viewport, ow > 0, oh > 0 {
            let fit = min(v.0 / Double(ow), v.1 / Double(oh))
            let displayLong = Double(max(ow, oh)) * fit * viewportZoom
            fitted = long * displayLong / Double(max(ow, oh))
        } else {
            fitted = Double(policy?.previewLongSide ?? 2048)
        }
        let maxByPixels = floor(sqrt(Double(policy?.maxPreviewSourcePixels ?? MemoryPolicy.maxPreviewPixels) * long / short))
        let cap = max(1, Int(min(long, maxByPixels, Double(policy?.previewLongSide ?? 4096))))
        return min(max(Int(fitted.rounded()), min(Self.minInteractiveSide, cap)), cap)
    }

    /// Every value a film's presets fill: a film change resets them.
    private static let presetPaths = ["rms_granularity", "density_min", "uniformity", "particle_scale_sublayers"]
        .map { "film_render.grain.\($0)" } + [
            "film_render.dir_couplers.gamma_samelayer_rgb", "film_render.dir_couplers.gamma_interlayer_r_to_gb",
            "film_render.dir_couplers.gamma_interlayer_g_to_rb", "film_render.dir_couplers.gamma_interlayer_b_to_rg",
            "film_render.halation.halation_strength", "film_render.halation.halation_first_sigma_um",
        ]

    /// A new film brings its own presets; a slide scans directly, and a film
    /// with a target paper prints on it (macOS EditorModel.chooseFilm).
    func chooseFilm(_ id: String) {
        withUndo { edit = filmEdit(edit, id) }
        changed()
    }

    private func filmEdit(_ from: Edit, _ id: String) -> Edit {
        var params = from.params.with("film_render.development_time", .null)
        for path in Self.presetPaths { params = params.with(path, .null) }
        guard let catalog, let film = catalog.stock(id) else { return Edit(film: id, paper: from.paper, params: params) }
        params = params.with("io.scan_film", .bool(film.positive))
        var paper = from.paper
        if let target = film.targetPrint, catalog.papers.contains(where: { $0.id == target }), paper != target {
            paper = target
            params = params.with("print_render.development_time", .null)
        }
        return Edit(film: id, paper: paper, params: params)
    }

    func choosePaper(_ id: String) {
        withUndo { edit = paperEdit(edit, id) }
        changed()
    }

    private func paperEdit(_ from: Edit, _ id: String) -> Edit {
        Edit(film: from.film, paper: id, params: from.params.with("print_render.development_time", .null))
    }

    func setScanFilm(_ scan: Bool) { set("io.scan_film", .bool(scan)) }
    func setFilmDevelopmentTime(_ t: Double?) { set("film_render.development_time", t.map(JSON.number) ?? .null) }
    func setPaperDevelopmentTime(_ t: Double?) { set("print_render.development_time", t.map(JSON.number) ?? .null) }

    /// The defaults again, keeping the film and paper (macOS EditorModel.reset).
    func resetAdjustments() {
        guard let catalog else { return }
        let scan = catalog.stock(edit.film)?.positive ?? false
        withUndo {
            edit.params = catalog.defaults.with("io.scan_film", .bool(scan))
            match = newMatch()
        }
        changed()
    }

    func rotate(_ quarterTurns: Int) {
        if let session = cropSession { session.rotate(quarterTurns); return }
        withUndo { rotation = Crop.turns(rotation + quarterTurns) }
        scheduleSave()
    }

    func toggleFlip() {
        if let session = cropSession { session.toggleFlip(); return }
        withUndo { flip.toggle() }
        scheduleSave()
    }

    // Grain lanes are null until edited: the film's preset applies.
    func stockDefaults(_ path: String) -> [Double] {
        currentFilm?.grain[String(path.split(separator: ".").last ?? "")] ?? []
    }

    func stockValues(_ path: String) -> [Double] {
        let values = get(path)?.numbers ?? []
        return values.isEmpty ? stockDefaults(path) : values
    }

    func setStock(_ path: String, _ index: Int, _ value: Double, interactive: Bool) {
        var values = stockValues(path)
        guard values.indices.contains(index) else { return }
        values[index] = value
        let preset = stockDefaults(path)
        let atPreset = values.count == preset.count && zip(values, preset).allSatisfy { JSON.near($0, $1) }
        set(path, atPreset ? .null : .array(values.map(JSON.number)), interactive: interactive)
    }

    // MARK: Crop and border

    /// The photograph's size as decoded: what the crop and border measure.
    var sourceSize: (Int, Int)? { photoSize ?? frame.map { ($0.image.width, $0.image.height) } }

    /// The exported photograph's size before its border: cropped and turned.
    var outputSize: (Int, Int)? { sourceSize.map { Crop.outputSize(crop, rotation, $0.0, $0.1) } }

    func beginCrop() {
        guard cropSession == nil, !exporting, let size = sourceSize, frame != nil else { return }
        showingOriginal = false
        cropSession = CropSession(crop, sourceW: size.0, sourceH: size.1, rotation: rotation, flip: flip)
    }

    func endCrop(apply: Bool) {
        guard let session = cropSession else { return }
        if apply {
            withUndo {
                crop = session.committed()
                rotation = session.rotation
                flip = session.flip
            }
            scheduleSave()
        }
        cropSession = nil
        // A pending brightness match waited for the crop.
        markDirty()
    }

    func updateBorder(interactive: Bool = false, _ change: (inout BorderSettings) -> Void) {
        if interactive {
            if dragBase == nil { dragBase = snapshot }
            change(&border)
        } else {
            withUndo { change(&border) }
        }
        scheduleSave()
    }

    func settleBorder() { commitDrag() }

    // MARK: Opening

    /// Opens a copy of the picked file: kept in Application Support, where
    /// the engine reads it and it survives relaunch. The edit stays, as the
    /// web app keeps it for the next photograph.
    func open(_ picked: URL, name: String? = nil) async {
        openedExplicitly = true
        busy = true
        defer { busy = false }
        do {
            let name = name ?? picked.lastPathComponent
            let dir = Storage.support.appendingPathComponent("photo")
            try? FileManager.default.removeItem(at: dir)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let target = dir.appendingPathComponent(name.replacingOccurrences(of: "/", with: "_"))
            let scoped = picked.startAccessingSecurityScopedResource()
            defer { if scoped { picked.stopAccessingSecurityScopedResource() } }
            try FileManager.default.copyItem(at: picked, to: target)
            generation += 1
            photo = Photo(name: name, url: target, generation: generation)
            rotation = 0
            flip = false
            crop = CropSettings()
            // The exposure above the last photograph's match carries over; the
            // match is solved anew once the first render confirms a RAW.
            let offset = (get("prep.exposure_ev")?.number ?? 0) - (match?.ev ?? 0)
            raw = false
            match = nil
            edit.params = edit.params.with("prep.exposure_ev", .number(min(max(offset, -3), 3)))
            forgetPhotoState()
            status = tr("Developing {name}…", ["name": name])
            changed()
            _ = try? await engine?.call("release_thumbnails", urgent: false)
        } catch {
            message = Message(text: tr("Couldn’t open the photo: {message}", ["message": error.localizedDescription]), error: true)
        }
    }

    func openSample() async {
        guard let url = Bundle.main.url(forResource: "DSC_2498", withExtension: "dng") else { return }
        await open(url)
    }

    // MARK: Rendering

    private func previewURL(_ name: String) -> URL { Storage.cache("preview").appendingPathComponent(name) }

    /// The newest edit, once: a settled frame sized to the fitted viewport,
    /// or while a slider moves a smaller frame aiming at `budgetMS`. Edits
    /// made meanwhile wait, and only the last renders next.
    private func render() async {
        guard let photo, let engine else { return }
        let edit = edit
        let interactive = dragging
        var scale = 0.25
        if let dims = dimensions {
            let (w, h) = dims
            let settled = settledLongSide(w, h)
            let side = interactive ? min(max(Self.minInteractiveSide, Int((Double(settled) * interactiveScale).rounded())), settled) : settled
            scale = min(Double(side) / Double(max(w, h)), 1)
        }
        let key = "\(photo.generation)|\(edit.hashValue)|\(Int((scale * 1000).rounded()))"
        if key == lastKey { return }
        busy = true
        let preview = previewURL("preview-\(photo.generation % 2).rgba")
        let t0 = Date()
        do {
            var fields: [String: JSON] = [
                "input": .string(photo.url.path), "source_generation": .number(Double(photo.generation)),
                "film": .string(edit.film), "paper": .string(edit.paper), "params": edit.params,
                "limit_preview": true, "preview_path": .string(preview.path),
            ]
            if scale < 1 { fields["interactive_scale"] = .number(scale) }
            let result = try await engine.call("render", fields)
            let width = Int(result["width"]?.number ?? 0), height = Int(result["height"]?.number ?? 0)
            if dimensions == nil, let pw = result["photo_width"]?.number, let ph = result["photo_height"]?.number {
                dimensions = (Int(pw), Int(ph))
                // The first frame was a quick one; the settled frame follows.
                markDirty()
            }
            if let sw = result["source_width"]?.number, let sh = result["source_height"]?.number { photoSize = (Int(sw), Int(sh)) }
            if let isRaw = result["raw"]?.bool, photo.generation == self.photo?.generation, raw != isRaw {
                raw = isRaw
                if isRaw && match == nil && Prefs.bool("matchNewRaws", true) { match = Match() }
                else if !isRaw { match = nil; matchFailure = nil }
                scheduleSave()
            }
            let image = try await Task.detached { try Self.image(rgba: preview, width: width, height: height) }.value
            let wall = Date().timeIntervalSince(t0) * 1000
            if interactive {
                let elapsed = max(result["elapsed_ms"]?.number ?? wall, wall)
                interactiveScale = min(max(interactiveScale * sqrt(Self.budgetMS / max(elapsed, 1)), 0.15), 1)
            } else {
                settledRenderedLongSide = max(width, height)
            }
            if photo.generation == self.photo?.generation {
                frame = Frame(image: image, edit: edit, interactive: interactive)
                lastKey = key
                status = "\(width)×\(height) · \(Int(result["elapsed_ms"]?.number ?? 0)) ms"
            }
        } catch {
            lastKey = key
            message = Message(text: error.localizedDescription, error: true)
        }
        busy = false
        if self.edit != edit || dragging != interactive { markDirty() }
    }

    nonisolated static func image(rgba url: URL, width: Int, height: Int) throws -> CGImage {
        let data = try Data(contentsOf: url)
        guard width > 0, height > 0, data.count >= width * height * 4, let provider = CGDataProvider(data: data as CFData),
              let image = CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                  bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                                  provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
        else { throw Engine.Failure(message: "The engine's preview couldn't be read.") }
        return image
    }

    /// Show Original: the photograph before any film, while held.
    func holdOriginal(_ hold: Bool) {
        showingOriginal = hold
        guard hold, original == nil, let photo, let engine else { return }
        let url = previewURL("original.rgba")
        Task {
            do {
                let r = try await engine.call("original", ["input": .string(photo.url.path), "params": edit.params,
                                                           "limit_preview": true, "preview_path": .string(url.path)])
                let image = try Self.image(rgba: url, width: Int(r["width"]?.number ?? 0), height: Int(r["height"]?.number ?? 0))
                if photo.generation == self.photo?.generation { original = image }
            } catch {
                message = Message(text: error.localizedDescription, error: true)
            }
        }
    }

    // MARK: Stock previews

    /// Stock previews by stock id, with the key of what they show.
    private(set) var thumbnails: [String: (key: String, image: CGImage)] = [:]
    @ObservationIgnored private var thumbnailJobs: Set<String> = []

    func tileEdit(_ stock: Stock) -> Edit { stock.paper ? paperEdit(edit, stock.id) : filmEdit(edit, stock.id) }

    /// What a tile shows: the photograph, its crop and the tile's edit.
    func tileKey(_ stock: Stock) -> String? {
        photo.map { "\($0.generation)|\(crop.hashValue)|\(tileEdit(stock).hashValue)" }
    }

    /// Asks for `stock`'s preview, behind the photograph's own renders.
    func wantThumbnail(_ stock: Stock, longSide: Int) {
        guard stockPreviews, let photo, let engine, let key = tileKey(stock),
              thumbnails[stock.id]?.key != key, !thumbnailJobs.contains(stock.id) else { return }
        let tile = tileEdit(stock)
        let cut = crop
        thumbnailJobs.insert(stock.id)
        let url = Storage.cache("thumbnails").appendingPathComponent("\(stock.id).rgba")
        Task {
            defer { thumbnailJobs.remove(stock.id) }
            do {
                var fields: [String: JSON] = [
                    "input": .string(photo.url.path), "source_generation": .number(Double(photo.generation)),
                    "film": .string(tile.film), "paper": .string(tile.paper), "params": tile.params,
                    "long_side": .number(Double(min(max(longSide, 16), 1024))), "preview_path": .string(url.path),
                ]
                if !cut.isFull { fields["crop"] = cut.json }
                let r = try await engine.call("thumbnail", fields, urgent: false)
                let image = try Self.image(rgba: url, width: Int(r["width"]?.number ?? 0), height: Int(r["height"]?.number ?? 0))
                if photo.generation == self.photo?.generation, stockPreviews { thumbnails[stock.id] = (key, image) }
            } catch {
                print("thumbnail \(stock.id): \(error.localizedDescription)")
            }
        }
    }

    func isFavorite(_ stock: Stock) -> Bool { (stock.paper ? favoritePapers : favoriteFilms).contains(stock.id) }

    func toggleFavorite(_ stock: Stock) {
        var list = stock.paper ? favoritePapers : favoriteFilms
        if let i = list.firstIndex(of: stock.id) { list.remove(at: i) } else { list.append(stock.id) }
        if stock.paper { favoritePapers = list } else { favoriteFilms = list }
        Prefs.set(stock.paper ? "favoritePapers" : "favoriteFilms", list.joined(separator: ","))
    }

    // MARK: Actions

    private(set) var balancing = false

    /// The magenta and yellow shifts that print a mid-grey neutral.
    func balancePrint() {
        guard !balancing, let engine else { return }
        let asked = edit
        balancing = true
        Task {
            defer { balancing = false }
            do {
                let r = try await engine.call("balance_print", ["film": .string(asked.film), "paper": .string(asked.paper), "params": asked.params])
                let m = r["m_filter_shift"]?.number ?? 0, y = r["y_filter_shift"]?.number ?? 0
                withUndo { edit.params = edit.params.with("enlarger.m_filter_shift", .number(m)).with("enlarger.y_filter_shift", .number(y)) }
                changed()
                message = Message(text: tr("Print balanced: magenta {m}, yellow {y}", ["m": String(format: "%.2f", m), "y": String(format: "%.2f", y)]))
            } catch {
                message = Message(text: tr("Balance Print failed: {message}", ["message": error.localizedDescription]), error: true)
            }
        }
    }

    // MARK: Export

    /// The name the exported file takes.
    var exportName: String {
        let stem = (photo?.name as NSString?)?.deletingPathExtension ?? "photo"
        return "\(stem)-\(edit.film).\(exportOptions.format.ext)"
    }

    /// The edit at full size, rendered in tiles under the memory policy and
    /// saved by the engine with the crop, flip, turn, border and options.
    /// `then` gets the file once it's written.
    func export(then deliver: @escaping @MainActor (URL) async -> Void) {
        guard let photo, let engine, let policy, !exporting, cropSession == nil else { return }
        commitDrag()
        let options = exportOptions
        let turns = rotation, flipped = flip, cut = crop, border = border
        exporting = true
        exportProgress = (0, 0)
        Task {
            // A pending brightness match first: the export is what it shows.
            await awaitMatch()
            let asked = edit
            let dir = Storage.cache("export")
            try? FileManager.default.removeItem(at: dir)
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let out = dir.appendingPathComponent(exportName)
            let cancel = dir.appendingPathComponent("cancel.flag")
            exportCancel = cancel
            message = Message(text: tr("Rendering for export…"), cancellable: true)
            defer {
                exporting = false
                exportProgress = nil
                exportCancel = nil
                try? FileManager.default.removeItem(at: cancel)
                // The preview's frame comes back at its own size.
                lastKey = nil
                markDirty()
            }
            do {
                let (w, h) = photoSize.map { Crop.outputSize(cut, turns, $0.0, $0.1) } ?? (0, 0)
                var fields: [String: JSON] = [
                    "input": .string(photo.url.path), "film": .string(asked.film), "paper": .string(asked.paper),
                    "params": asked.params.with("io.output_color_space", .string(options.colorSpace.rawValue)),
                    "output": .string(out.path), "save_options": options.saveOptions, "crop_after_post": true,
                    "rotate_cw": .number(Double(turns)), "flip": .bool(flipped),
                    "target_tile_pixels": .number(Double(policy.exportTilePixels)), "max_halo": .number(Double(policy.exportMaxHalo)),
                    "progress": true, "cancel_path": .string(cancel.path),
                ]
                if !cut.isFull { fields["crop"] = cut.json }
                if border.exported(w, h) {
                    fields["border"] = .string(border.style.rawValue)
                    fields["border_options"] = border.options
                    fields["instagram"] = .bool(border.instagram)
                }
                if let fit = options.fit { fields["fit"] = fit }
                _ = try await engine.call("export_tiled", fields) { stage, done, total in
                    Task { @MainActor in
                        guard self.exporting else { return }
                        self.exportProgress = (done, total)
                        let text: String? = switch stage {
                        case "decode": tr("Decoding…")
                        case "tiles", "pass1", "render": total > 0 ? tr("Rendering tile {done}/{total}…", ["done": done, "total": total]) : tr("Rendering for export…")
                        case "finish", "save": tr("Saving…")
                        default: nil
                        }
                        if let text { self.message = Message(text: text, cancellable: true) }
                    }
                }
                message = nil
                await deliver(out)
            } catch {
                let text = error.localizedDescription
                if text.localizedCaseInsensitiveContains("cancel") || FileManager.default.fileExists(atPath: cancel.path) {
                    message = Message(text: tr("Export cancelled"))
                } else {
                    message = Message(text: tr("Export failed: {message}", ["message": text]), error: true)
                }
            }
        }
    }

    /// The `.cube` name desktop suggests (File › Export LUT…).
    var lutName: String { "\(edit.film)_\(edit.paper).cube" }

    /// A 33³ `.cube` of the film and paper as set; `then` gets the file.
    func exportLut(then deliver: @escaping @MainActor (URL) async -> Void) {
        guard let engine, catalog != nil, !exporting else { return }
        let asked = edit
        Task {
            let dir = Storage.cache("lut")
            try? FileManager.default.removeItem(at: dir)
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let out = dir.appendingPathComponent(lutName)
            message = Message(text: tr("Exporting LUT…"))
            do {
                _ = try await engine.call("export_lut", [
                    "film": .string(asked.film), "paper": .string(asked.paper), "params": asked.params,
                    "size": 33, "output": .string(out.path),
                ])
                message = nil
                await deliver(out)
            } catch {
                message = Message(text: tr("Couldn’t export the LUT: {message}", ["message": error.localizedDescription]), error: true)
            }
        }
    }

    func cancelExport() {
        guard exporting, let cancel = exportCancel else { return }
        message = Message(text: tr("Cancelling export…"))
        FileManager.default.createFile(atPath: cancel.path, contents: nil)
    }

    /// Adds an exported file to the photo library.
    func saveToPhotos(_ file: URL) async {
        let status = await PHPhotoLibrary.requestAuthorization(for: .addOnly)
        guard status == .authorized || status == .limited else {
            message = Message(text: tr("Negs can’t add to Photos. Allow it in Settings › Privacy › Photos."), error: true, file: file)
            return
        }
        do {
            try await PHPhotoLibrary.shared().performChanges {
                PHAssetCreationRequest.forAsset().addResource(with: .photo, fileURL: file, options: nil)
            }
            message = Message(text: tr("Saved to Photos"), file: file)
        } catch {
            message = Message(text: tr("Couldn’t save to Photos: {message}", ["message": error.localizedDescription]), error: true, file: file)
        }
    }

    // MARK: Prep › Match camera brightness

    /// The match while it's on: the EV it solved, the inputs it solved for,
    /// and whether highlights held it back.
    struct Match: Equatable {
        var ev: Double?
        var inputs: String?
        var limited = false
    }

    /// A failed match: for the photograph (`inputs` nil) or until these inputs change.
    struct MatchFailure {
        let generation: Int
        let inputs: String?
        let message: String
    }

    private(set) var match: Match?
    private(set) var matchFailure: MatchFailure?
    private(set) var matching = false
    @ObservationIgnored private var referenceFor: Int?

    private func newMatch() -> Match? { raw && Prefs.bool("matchNewRaws", true) ? Match() : nil }

    /// Settings that can't change how bright the photograph develops, or are the user's own.
    private static let matchIgnores = [
        "prep", "enlarger.print_exposure", "post", "vignette", "film_render.grain", "io.rotate_cw", "io.flip", "io.crop",
        "io.crop_center", "io.crop_size", "io.output_color_space", "io.output_cctf_encoding", "settings.serial_grain",
    ]

    private var matchInputs: String {
        var p = edit.params
        for path in Self.matchIgnores { p = p.with(path, .null) }
        return "\(edit.film)|\(edit.paper)|\(p.hashValue)"
    }

    private var matchUnavailable: String? {
        guard let f = matchFailure, f.generation == photo?.generation, f.inputs == nil else { return nil }
        return f.message
    }

    private var matchFailedHere: Bool {
        guard let f = matchFailure, f.generation == photo?.generation, let inputs = f.inputs else { return false }
        return inputs == matchInputs
    }

    /// On, possible, and not failed for these settings.
    var matchActive: Bool { match != nil && raw && matchUnavailable == nil && !matchFailedHere }
    /// On and not solved for these settings: an export waits.
    var matchPending: Bool { matchActive && (match?.ev == nil || match?.inputs != matchInputs) }
    var matchedEV: Double { matchActive ? match?.ev ?? 0 : 0 }

    /// The note under the Exposure slider.
    var matchNote: String? {
        guard let m = match, raw else { return nil }
        if let unavailable = matchUnavailable { return tr(unavailable) }
        if matchFailedHere { return matchFailure.map { tr($0.message) } }
        if matchPending || matching { return tr("Matching…") }
        guard let ev = m.ev else { return nil }
        let value = String(format: "%@%.2f", ev >= 0 ? "+" : "−", abs(ev))
        return m.limited ? tr("Starts at {value} EV to match the camera, held back to protect highlights.", ["value": value])
            : tr("Starts at {value} EV to match the camera.", ["value": value])
    }

    /// On: from the match, Exposure back to 0. Off: the brightness stays, all of it Exposure's.
    func setMatch(_ on: Bool) {
        Prefs.set("matchNewRaws", on)
        guard on != (match != nil) else { return }
        withUndo {
            if on {
                match = Match()
                edit.params = edit.params.with("prep.exposure_ev", 0)
            } else {
                match = nil
            }
        }
        changed()
    }

    /// Prep's Exposure: the user's exposure above the match, within ±3 EV in all.
    var exposureOffset: Double { (get("prep.exposure_ev")?.number ?? 0) - matchedEV }

    func setExposureOffset(_ value: Double, interactive: Bool) {
        let m = matchedEV
        let offset = min(max((value / 0.05).rounded() * 0.05, -3 - m), 3 - m)
        set("prep.exposure_ev", .number(min(max(abs(offset) < 1e-9 ? m : m + offset, -3), 3)), interactive: interactive)
    }

    /// Solves the match when it's on and stale: the camera's own preview as
    /// the reference, then the exposure that develops the RAW as bright.
    private func reconcileMatch() async {
        guard !matching, matchPending, let photo, let engine, let size = photoSize else { return }
        let (w, h) = size
        let inputs = matchInputs
        let asked = edit
        let params = asked.params.with("prep", defaultValue("prep") ?? .null)
            .with("enlarger.print_exposure", defaultValue("enlarger.print_exposure") ?? .null)
        let reference = Storage.cache("match").appendingPathComponent("camera-brightness.png")
        matching = true
        defer { matching = false }
        do {
            if referenceFor != photo.generation {
                let r = try await engine.call("brightness_reference", [
                    "input": .string(photo.url.path), "reference_path": .string(reference.path),
                    "expected_width": .number(Double(w)), "expected_height": .number(Double(h)),
                ])
                if r["usable"]?.bool == false {
                    if photo.generation == self.photo?.generation {
                        matchFailure = MatchFailure(generation: photo.generation, inputs: nil,
                                                    message: r["reason"]?.text ?? "The camera preview couldn’t be read.")
                    }
                    return
                }
                referenceFor = photo.generation
            }
            let r = try await engine.call("place_exposure", [
                "input": .string(photo.url.path), "source_generation": .number(Double(photo.generation)),
                "film": .string(asked.film), "paper": .string(asked.paper), "params": params, "reference_path": .string(reference.path),
            ])
            guard photo.generation == self.photo?.generation, match != nil, matchInputs == inputs else { return }
            if let ev = r["exposure_ev"]?.number, ev.isFinite, abs(ev) <= 3 {
                applyMatch(ev, limited: r["highlight_limited"]?.bool == true, inputs: inputs)
            } else {
                matchFailure = MatchFailure(generation: photo.generation, inputs: inputs, message: "No reliable brightness match with these settings.")
            }
        } catch {
            guard photo.generation == self.photo?.generation, matchInputs == inputs else { return }
            let reason = error.localizedDescription
            let (text, photograph): (String, Bool) =
                reason.contains("midtone quantiles") ? ("The camera preview is too dark or too bright to match.", true)
                : reason.contains("±3 EV") ? ("Matching would take more than ±3 EV.", false)
                : ("No reliable brightness match with these settings.", false)
            matchFailure = MatchFailure(generation: photo.generation, inputs: photograph ? nil : inputs, message: text)
        }
    }

    /// Moves the total with the match, keeping the user's exposure above it.
    private func applyMatch(_ ev: Double, limited: Bool, inputs: String) {
        guard var next = match else { return }
        let offset = (get("prep.exposure_ev")?.number ?? 0) - (next.ev ?? 0)
        if next.ev == nil || abs(ev - next.ev!) >= 0.05 {
            next.ev = ev
            edit.params = edit.params.with("prep.exposure_ev", .number(min(max(abs(offset) < 1e-9 ? ev : ev + offset, -3), 3)))
            changed()
        }
        next.inputs = inputs
        next.limited = limited
        match = next
    }

    /// Until a pending match is solved, for an export.
    private func awaitMatch() async {
        for _ in 0..<1200 {
            if !matchPending && !matching { return }
            if !matching { await reconcileMatch() } else { try? await Task.sleep(for: .milliseconds(25)) }
        }
    }

    // MARK: Memory

    /// iOS asks for memory back: the previews and the engine's caches go.
    func releaseMemory() {
        thumbnails = [:]
        original = nil
        Task { await engine?.releaseCaches() }
        lastKey = nil
    }
}
