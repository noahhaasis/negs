import Foundation
import Compression

/// A preset: a file in the app's presets folder holding Python spektrafilm's
/// saved GUI state, named after the file (docs/presets-design.md, Android
/// Presets.kt). The engine reads and writes the format; this only handles
/// the files.
struct PresetFile: Hashable {
    let url: URL
    let size: Int
    let modified: Date
    var name: String { url.deletingPathExtension().lastPathComponent }
}

/// What the engine made of a preset file.
enum PresetStatus: Equatable {
    case valid(film: String, paper: String, scan: Bool, text: String)
    case invalid(String)
}

struct PresetError: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

/// One naming policy on every platform (Android PresetName, macOS
/// PresetName, web presets.js): names Windows, macOS and Linux all accept as
/// file names, compared without regard to case or Unicode form.
enum PresetName {
    static let maxLength = 120
    private static let invalid = Set("/\\:*?\"<>|".unicodeScalars)
    private static let reserved: Set<String> = Set(["CON", "PRN", "AUX", "NUL"] + (1...9).flatMap { ["COM\($0)", "LPT\($0)"] })

    /// Why `name` can't name a preset, or nil.
    static func problem(_ name: String) -> String? {
        if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return tr("Enter a name.") }
        if name.unicodeScalars.count > maxLength { return tr("Use at most {n} characters.", ["n": maxLength]) }
        if name.unicodeScalars.contains(where: { $0.properties.generalCategory == .control || invalid.contains($0) }) {
            return tr("A name can’t contain / \\ : * ? \" < > or |.")
        }
        if name.hasPrefix(".") { return tr("A name can’t start with a period.") }
        if name.hasSuffix(".") || name.hasSuffix(" ") || name.hasPrefix(" ") {
            return tr("A name can’t start with a space or end with a space or period.")
        }
        let stem = name.split(separator: ".", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? name
        if reserved.contains(stem.uppercased().trimmingCharacters(in: .whitespaces)) {
            return tr("“{name}” is reserved on Windows.", ["name": name])
        }
        return nil
    }

    /// Names that are the same preset: Unicode-normalized and case-folded.
    static func key(_ name: String) -> String { name.precomposedStringWithCanonicalMapping.lowercased() }

    /// `name`, or "name 2", "name 3"… the first not in `taken` (keys).
    static func unique(_ name: String, _ taken: Set<String>) -> String {
        if !taken.contains(key(name)) { return name }
        var n = 2
        while taken.contains(key("\(name) \(n)")) { n += 1 }
        return "\(name) \(n)"
    }

    /// A file's name as a preset name: invalid characters become spaces.
    static func from(_ fileName: String) -> String {
        let spaced: [Character] = ["\n", "\r", "\u{0B}", "\u{0C}", "\u{85}", "\u{2028}", "\u{2029}"]
        var name = String(fileName.unicodeScalars.map { s -> Character in
            invalid.contains(s) || spaced.contains(Character(s)) ? " " : Character(s)
        })
        name = name.trimmingCharacters(in: CharacterSet(charactersIn: " .")).replacingOccurrences(of: "  ", with: " ")
        if name.unicodeScalars.count > maxLength {
            name = String(String.UnicodeScalarView(name.unicodeScalars.prefix(maxLength)))
                .trimmingCharacters(in: CharacterSet(charactersIn: " ."))
        }
        return problem(name) == nil ? name : "Preset"
    }

    /// The name without its extension, as desktop names an imported file.
    static func stem(_ fileName: String) -> String {
        let stem = (fileName as NSString).deletingPathExtension
        return stem.isEmpty ? fileName : stem
    }
}

/// The presets folder (Android PresetLibrary, macOS PresetLibrary). Only the
/// app writes here, one change at a time (the caller serializes them);
/// writes never replace a file, and renames and deletes act only on the
/// file as it was listed.
///
/// The user's order is `.order.json` in the folder, `{"order": [file names]}`,
/// as on desktop: presets it doesn't name follow in name order; added presets
/// go to the end.
struct PresetLibrary {
    /// Larger files aren't GUI states.
    static let maxFileBytes = 1_048_576

    let folder: URL
    private var orderFile: URL { folder.appendingPathComponent(".order.json") }
    private var files: FileManager { .default }

    func list() throws -> [PresetFile] {
        guard files.fileExists(atPath: folder.path) else { return [] }
        let keys: [URLResourceKey] = [.isRegularFileKey, .fileSizeKey, .contentModificationDateKey]
        let found = try files.contentsOfDirectory(at: folder, includingPropertiesForKeys: keys)
            .filter { !$0.lastPathComponent.hasPrefix(".") && $0.pathExtension.lowercased() == "json" }
            .compactMap(Self.file)
            .sorted { PresetName.key($0.name) < PresetName.key($1.name) }
        var position: [String: Int] = [:]
        for (i, n) in readOrder().enumerated() where position[PresetName.key(n)] == nil { position[PresetName.key(n)] = i }
        // Stable: unordered files keep their name order after the ordered ones.
        return found.enumerated().sorted {
            let a = position[PresetName.key($0.element.name)] ?? .max, b = position[PresetName.key($1.element.name)] ?? .max
            return a != b ? a < b : $0.offset < $1.offset
        }.map(\.element)
    }

    private static func file(_ url: URL) -> PresetFile? {
        guard let v = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .contentModificationDateKey]),
              v.isRegularFile == true else { return nil }
        return PresetFile(url: url, size: v.fileSize ?? 0, modified: v.contentModificationDate ?? .distantPast)
    }

    /// Remembers this order of the presets.
    func setOrder(_ presets: [PresetFile]) throws { try writeOrder(presets.map(\.name)) }

    /// Writes `data` as a new preset named `name`, or "name 2"… if taken.
    func add(_ data: Data, name: String) throws -> PresetFile {
        if let problem = PresetName.problem(name) { throw PresetError(problem) }
        try files.createDirectory(at: folder, withIntermediateDirectories: true)
        let temporary = folder.appendingPathComponent(".\(UUID().uuidString).tmp")
        try data.write(to: temporary)
        defer { try? files.removeItem(at: temporary) }
        var taken = Set(try list().map { PresetName.key($0.name) })
        for _ in 0..<1000 {
            let candidate = PresetName.unique(name, taken)
            let target = folder.appendingPathComponent("\(candidate).json")
            do {
                try files.moveItem(at: temporary, to: target)
            } catch CocoaError.fileWriteFileExists {
                taken.insert(PresetName.key(candidate))
                continue
            }
            try writeOrder(try list().map(\.name).filter { PresetName.key($0) != PresetName.key(candidate) } + [candidate])
            guard let file = Self.file(target) else { throw PresetError(tr("Couldn’t save the preset.")) }
            return file
        }
        throw PresetError(tr("Couldn’t find a free name for the preset."))
    }

    func rename(_ preset: PresetFile, to name: String) throws -> PresetFile {
        if let problem = PresetName.problem(name) { throw PresetError(problem) }
        try verify(preset)
        if PresetName.key(name) != PresetName.key(preset.name),
           try list().contains(where: { PresetName.key($0.name) == PresetName.key(name) }) {
            throw PresetError(tr("A preset named “{name}” already exists.", ["name": name]))
        }
        let target = folder.appendingPathComponent("\(name).json")
        // rename(2): a change of case alone renames the same file in place.
        guard Foundation.rename(preset.url.path, target.path) == 0, let file = Self.file(target) else {
            throw PresetError(tr("Couldn’t rename the preset."))
        }
        var order = readOrder()
        if let i = order.firstIndex(where: { PresetName.key($0) == PresetName.key(preset.name) }) {
            order[i] = name
            try writeOrder(order)
        }
        return file
    }

    func delete(_ preset: PresetFile) throws {
        try verify(preset)
        do { try files.removeItem(at: preset.url) } catch { throw PresetError(tr("Couldn’t delete the preset.")) }
        try writeOrder(readOrder().filter { PresetName.key($0) != PresetName.key(preset.name) })
    }

    func read(_ preset: PresetFile) throws -> Data {
        try verify(preset)
        return try Self.read(preset.url)
    }

    static func read(_ url: URL) throws -> Data {
        let size = (try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0
        if size > maxFileBytes { throw PresetError(tr("The file is too large to be a preset.")) }
        return try Data(contentsOf: url)
    }

    /// A file's bytes as the text the engine reads: UTF-8, without a byte order mark.
    static func text(_ data: Data) throws -> String {
        guard var text = String(data: data, encoding: .utf8) else { throw PresetError(tr("The file isn’t text.")) }
        if text.hasPrefix("\u{FEFF}") { text.removeFirst() }
        return text
    }

    /// Preset names in the user's order; none if the file is missing or unreadable.
    private func readOrder() -> [String] {
        guard let data = try? Data(contentsOf: orderFile),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let order = object["order"] as? [Any] else { return [] }
        return order.compactMap { ($0 as? String).map { $0.hasSuffix(".json") ? String($0.dropLast(5)) : $0 } }
    }

    private func writeOrder(_ names: [String]) throws {
        let data = try JSONSerialization.data(withJSONObject: ["order": names.map { "\($0).json" }])
        do { try data.write(to: orderFile, options: .atomic) } catch { throw PresetError(tr("Couldn’t save the presets’ order.")) }
    }

    /// The file is still the one listed: not replaced, edited or removed since.
    private func verify(_ preset: PresetFile) throws {
        guard let now = Self.file(preset.url), now.size == preset.size, now.modified == preset.modified else {
            throw PresetError(tr("“{name}” changed. The list has been updated; try again.", ["name": preset.name]))
        }
    }
}

/// Preset links (web/presets.js, Android PresetLink):
/// `https://getnegs.com/try/#preset=` then base64url of a version byte (1)
/// and the raw DEFLATE of the UTF-8 JSON {"name": …, "preset": the file's
/// text}. The web app opens them; Negs reads them when pasted.
enum PresetLink {
    static let base = "https://getnegs.com/try/"
    private static let key = "preset"
    private static let version: UInt8 = 1
    static let maxChars = 16_384
    private static let maxEnvelopeBytes = PresetLibrary.maxFileBytes + 4096

    /// The link for preset `text` named `name`, or nil if it would be too long to share.
    static func encode(name: String, text: String) -> String? {
        guard let json = try? JSONSerialization.data(withJSONObject: ["name": name, "preset": text]),
              let deflated = try? (json as NSData).compressed(using: .zlib) as Data else { return nil }
        let value = (Data([version]) + deflated).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        let link = "\(base)#\(key)=\(value)"
        return link.count - base.count > maxChars ? nil : link
    }

    /// The preset link's value in `text` (a pasted message), or nil if it has none.
    static func find(_ text: String) -> String? {
        guard let match = text.firstMatch(of: /[#&]preset=([A-Za-z0-9_-]*)/) else { return nil }
        return String(match.1)
    }

    /// A link value's name and preset text; throws a PresetError saying why it can't be read.
    static func decode(_ value: String) throws -> (name: String, preset: String) {
        if value.isEmpty { throw PresetError(tr("This preset link is empty.")) }
        if value.count + key.count + 2 > maxChars { throw PresetError(tr("This preset link is too long.")) }
        let damaged = PresetError(tr("This preset link is damaged or incomplete."))
        if value.count % 4 == 1 { throw damaged }
        var b64 = value.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        b64 += String(repeating: "=", count: (4 - b64.count % 4) % 4)
        guard let bytes = Data(base64Encoded: b64), let first = bytes.first else { throw damaged }
        if first != version {
            throw PresetError(tr("This preset link is from a newer Negs. Update the app, then open it again."))
        }
        let out = try inflate(bytes.dropFirst(), damaged: damaged)
        guard let envelope = (try? JSONSerialization.jsonObject(with: Data(try PresetLibrary.text(out).utf8))) as? [String: Any],
              let name = envelope["name"] as? String, let preset = envelope["preset"] as? String else { throw damaged }
        return (PresetName.from(name), preset)
    }

    /// Raw DEFLATE, refusing more than `maxEnvelopeBytes` of output.
    private static func inflate(_ input: Data, damaged: PresetError) throws -> Data {
        let capacity = maxEnvelopeBytes + 1
        var out = Data(count: capacity)
        let n = input.withUnsafeBytes { src in
            out.withUnsafeMutableBytes { dst in
                compression_decode_buffer(
                    dst.bindMemory(to: UInt8.self).baseAddress!, capacity,
                    src.bindMemory(to: UInt8.self).baseAddress!, input.count, nil, COMPRESSION_ZLIB)
            }
        }
        if n == 0 { throw damaged }
        if n >= capacity { throw PresetError(tr("The preset in this link is too large.")) }
        return out.prefix(n)
    }
}
