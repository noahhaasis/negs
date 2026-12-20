import Foundation
import CoreGraphics

/// The presets in the app's folder (Android Editor's presets, macOS Presets
/// pane, docs/presets-design.md): Python spektrafilm GUI-state files, in
/// desktop's format and the web's links. Applying one sets the film, paper
/// and Lab settings; Prep, the crop, rotation, border and Post stay
/// (presets::KEPT).
extension Editor {
    var canChangePresets: Bool { catalog != nil && cropSession == nil && !exporting && !presetsBusy }

    /// Lists the folder again and asks the engine about files it hasn't read.
    func reloadPresets() async {
        let listed: [PresetFile]
        do { listed = try presetLibrary.list() } catch {
            message = Message(text: tr("Couldn’t list the presets: {message}", ["message": error.localizedDescription]), error: true)
            listed = []
        }
        presets = listed
        let kept = Set(listed)
        presetStatus = presetStatus.filter { kept.contains($0.key) }
        let urls = Set(listed.map(\.url))
        presetThumbnails = presetThumbnails.filter { urls.contains($0.key) }
        for preset in listed where presetStatus[preset] == nil {
            do {
                presetStatus[preset] = try await validate(PresetLibrary.text(presetLibrary.read(preset)))
            } catch {
                presetStatus[preset] = .invalid(error.localizedDescription)
            }
        }
    }

    /// What the engine reads in preset `text`; throws if it can't be used here.
    private func validate(_ text: String) async throws -> PresetStatus {
        guard let engine else { throw PresetError(tr("The engine isn’t running.")) }
        let r = try await engine.call("preset_import", ["text": .string(text)], urgent: false)
        guard let film = r["film"]?.text else { throw PresetError(tr("The engine didn’t read a film.")) }
        guard let paper = r["paper"]?.text else { throw PresetError(tr("The engine didn’t read a paper.")) }
        guard catalog?.stock(film) != nil, catalog?.stock(paper) != nil else {
            throw PresetError(tr("This version of Negs doesn’t have the preset’s film or paper."))
        }
        return .valid(film: film, paper: paper, scan: r["params"]?.at("io.scan_film")?.bool == true, text: text)
    }

    /// One change to the folder at a time.
    private func changingPresets(_ work: () async throws -> Void) async rethrows {
        presetsBusy = true
        defer { presetsBusy = false }
        try await work()
    }

    /// The film, paper and Lab settings of `preset`. The engine keeps what a
    /// preset doesn't carry from the params it's given; asked again if they
    /// changed while it answered.
    func applyPreset(_ preset: PresetFile) {
        guard canChangePresets, case .valid(_, _, _, let text)? = presetStatus[preset], let engine else { return }
        Task {
            do {
                for _ in 0..<3 {
                    let asked = edit
                    let r = try await engine.call("preset_import", ["text": .string(text), "params": asked.params])
                    guard edit == asked else { continue }
                    guard let film = r["film"]?.text, let paper = r["paper"]?.text, let params = r["params"],
                          catalog?.stock(film) != nil, catalog?.stock(paper) != nil else {
                        throw PresetError(tr("This version of Negs doesn’t have the preset’s film or paper."))
                    }
                    replaceEdit(Edit(film: film, paper: paper, params: params))
                    appliedPreset = PresetName.key(preset.name)
                    message = Message(text: tr("Applied “{name}”.", ["name": preset.name]))
                    return
                }
            } catch {
                message = Message(text: tr("Couldn’t apply “{name}”: {message}", ["name": preset.name, "message": error.localizedDescription]), error: true)
                await reloadPresets()
            }
        }
    }

    /// The name a new preset starts with: the film's, made unique.
    var suggestedPresetName: String {
        PresetName.unique(PresetName.from(currentFilm?.name ?? edit.film), Set(presets.map { PresetName.key($0.name) }))
    }

    /// Why `name` can't name a new preset (or `renaming` renamed), or nil.
    func presetNameProblem(_ name: String, renaming: PresetFile? = nil) -> String? {
        if let problem = PresetName.problem(name) { return problem }
        if presets.contains(where: { $0 != renaming && PresetName.key($0.name) == PresetName.key(name) }) {
            return tr("A preset named “{name}” already exists.", ["name": name])
        }
        return nil
    }

    /// Saves the film, paper and Lab settings as a new preset named `name`.
    func newPreset(_ name: String) {
        guard canChangePresets, let engine else { return }
        let asked = edit
        Task {
            do {
                try await changingPresets {
                    let r = try await engine.call("preset_export", ["film": .string(asked.film), "paper": .string(asked.paper), "params": asked.params])
                    guard let text = r["text"]?.text else { throw PresetError(tr("The engine didn’t write the preset.")) }
                    let file = try presetLibrary.add(Data(text.utf8), name: name)
                    // The edit's settings are this preset's: it's the one ringed.
                    appliedPreset = PresetName.key(file.name)
                    message = Message(text: tr("Saved “{name}”", ["name": file.name]))
                }
            } catch {
                message = Message(text: tr("Couldn’t save the preset: {message}", ["message": error.localizedDescription]), error: true)
            }
            await reloadPresets()
        }
    }

    func renamePreset(_ preset: PresetFile, to name: String) {
        Task {
            do {
                try await changingPresets {
                    let renamed = try presetLibrary.rename(preset, to: name)
                    // The same file: what's known about it moves with it.
                    if let status = presetStatus.removeValue(forKey: preset) { presetStatus[renamed] = status }
                    if let thumb = presetThumbnails.removeValue(forKey: preset.url) { presetThumbnails[renamed.url] = thumb }
                    if appliedPreset == PresetName.key(preset.name) { appliedPreset = PresetName.key(renamed.name) }
                }
            } catch {
                message = Message(text: tr("Couldn’t rename “{name}”: {message}", ["name": preset.name, "message": error.localizedDescription]), error: true)
            }
            await reloadPresets()
        }
    }

    func deletePreset(_ preset: PresetFile) {
        Task {
            do {
                try await changingPresets {
                    try presetLibrary.delete(preset)
                    if appliedPreset == PresetName.key(preset.name) { appliedPreset = nil }
                    message = Message(text: tr("Deleted “{name}”", ["name": preset.name]))
                }
            } catch {
                message = Message(text: tr("Couldn’t delete “{name}”: {message}", ["name": preset.name, "message": error.localizedDescription]), error: true)
            }
            await reloadPresets()
        }
    }

    /// Moves `preset` `by` places in the list, and remembers the order.
    func movePreset(_ preset: PresetFile, by: Int) {
        guard let from = presets.firstIndex(of: preset) else { return }
        let to = min(max(from + by, 0), presets.count - 1)
        guard to != from else { return }
        var list = presets
        list.insert(list.remove(at: from), at: to)
        presets = list
        do { try presetLibrary.setOrder(list) } catch {
            message = Message(text: tr("Couldn’t save the order: {message}", ["message": error.localizedDescription]), error: true)
            Task { await reloadPresets() }
        }
    }

    /// Copies each file the engine reads into the presets, under its own
    /// name ("name 2"… if taken), and says which it refused.
    func importPresets(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        Task {
            var added: [String] = [], failures: [String] = []
            await changingPresets {
                for url in urls {
                    let fileName = url.lastPathComponent
                    let access = url.startAccessingSecurityScopedResource()
                    defer { if access { url.stopAccessingSecurityScopedResource() } }
                    do {
                        let data = try PresetLibrary.read(url)
                        _ = try await validate(PresetLibrary.text(data))
                        added.append(try presetLibrary.add(data, name: PresetName.from(PresetName.stem(fileName))).name)
                    } catch {
                        failures.append("\(fileName): \(error.localizedDescription)")
                    }
                }
            }
            await reloadPresets()
            let failed = failures.joined(separator: "\n")
            if failures.isEmpty {
                message = Message(text: added.count == 1
                    ? tr("Added “{name}” to the presets", ["name": added[0]])
                    : tr("Added {n} presets", ["n": added.count]))
            } else if added.isEmpty {
                message = Message(text: (failures.count == 1 ? tr("Couldn’t import {failures}") : tr("No presets were imported. {failures}"))
                    .replacingOccurrences(of: "{failures}", with: failed), error: true)
            } else {
                message = Message(text: tr("Added {n} presets. Not imported: {failures}", ["n": added.count])
                    .replacingOccurrences(of: "{failures}", with: failed), error: true)
            }
        }
    }

    /// A preset link (web/presets.js links) in `text`; false if it has none.
    @discardableResult
    func importPresetLink(_ text: String) -> Bool {
        guard let value = PresetLink.find(text) else { return false }
        Task {
            do {
                try await changingPresets {
                    let (name, preset) = try PresetLink.decode(value)
                    _ = try await validate(preset)
                    let file = try presetLibrary.add(Data(preset.utf8), name: name)
                    message = Message(text: tr("Added “{name}” to the presets", ["name": file.name]))
                }
            } catch {
                message = Message(text: tr("Couldn’t add the preset: {message}", ["message": error.localizedDescription]), error: true)
            }
            await reloadPresets()
        }
        return true
    }

    /// `preset`'s file, copied where the share sheet or Files can take it,
    /// and a link that opens it in the web app (nil if too long).
    func presetForSharing(_ preset: PresetFile) -> (file: URL, link: URL?)? {
        do {
            let data = try presetLibrary.read(preset)
            let dir = Storage.cache("shared")
            try? FileManager.default.removeItem(at: dir)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let file = dir.appendingPathComponent("\(preset.name).json")
            try data.write(to: file)
            let link = (try? PresetLibrary.text(data)).flatMap { PresetLink.encode(name: preset.name, text: $0) }.flatMap(URL.init(string:))
            return (file, link)
        } catch {
            message = Message(text: tr("Couldn’t share “{name}”: {message}", ["name": preset.name, "message": error.localizedDescription]), error: true)
            Task { await reloadPresets() }
            return nil
        }
    }

    /// What a preset's tile shows: the photograph, its crop, what the preset keeps, and the preset.
    func presetTileKey(_ preset: PresetFile) -> String? {
        guard let photo, case .valid(_, _, _, let text)? = presetStatus[preset] else { return nil }
        let kept = (catalog?.presetKept ?? []).map { get($0).map { "\($0)" } ?? "-" }.joined(separator: ",")
        return "\(photo.generation)|\(crop.hashValue)|\(kept)|\(text.hashValue)"
    }

    /// Asks for `preset`'s preview: the photograph developed through it, behind the photograph's own renders.
    func wantPresetThumbnail(_ preset: PresetFile, longSide: Int) {
        guard let photo, let engine, case .valid(_, _, _, let text)? = presetStatus[preset],
              let key = presetTileKey(preset), presetThumbnails[preset.url]?.key != key,
              !presetThumbnailJobs.contains(preset.url) else { return }
        let base = edit, cut = crop
        presetThumbnailJobs.insert(preset.url)
        let url = Storage.cache("thumbnails").appendingPathComponent("preset-\(abs(preset.url.path.hashValue)).rgba")
        Task {
            defer { presetThumbnailJobs.remove(preset.url) }
            do {
                var fields: [String: JSON] = [
                    "input": .string(photo.url.path), "source_generation": .number(Double(photo.generation)),
                    "film": .string(base.film), "paper": .string(base.paper), "params": base.params,
                    "preset": .string(text), "long_side": .number(Double(min(max(longSide, 16), 1024))),
                    "preview_path": .string(url.path),
                ]
                if !cut.isFull { fields["crop"] = cut.json }
                let r = try await engine.call("thumbnail", fields, urgent: false)
                let image = try Self.image(rgba: url, width: Int(r["width"]?.number ?? 0), height: Int(r["height"]?.number ?? 0))
                if photo.generation == self.photo?.generation { presetThumbnails[preset.url] = (key, image) }
            } catch {
                print("preset thumbnail \(preset.name): \(error.localizedDescription)")
            }
        }
    }
}

extension NSItemProvider {
    /// The object as `T`, read from the provider.
    func loadObject<T: _ObjectiveCBridgeable>(ofClass: T.Type) async throws -> T? where T._ObjectiveCType: NSItemProviderReading {
        try await withCheckedThrowingContinuation { done in
            _ = loadObject(ofClass: T.self) { object, error in
                if let error { done.resume(throwing: error) } else { done.resume(returning: object) }
            }
        }
    }
}
