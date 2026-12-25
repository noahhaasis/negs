import Foundation

enum ExportFormat: String, CaseIterable, Codable, Identifiable {
    case jpeg, png, tiff
    var id: String { rawValue }
    var label: String { rawValue.uppercased() }
    var ext: String { self == .jpeg ? "jpg" : rawValue }
}

enum ExportColorSpace: String, CaseIterable, Codable, Identifiable {
    case srgb = "sRGB", displayP3 = "Display P3", adobeRGB = "Adobe RGB (1998)"
    var id: String { rawValue }
    var label: String { self == .adobeRGB ? "Adobe RGB" : rawValue }
}

/// Android ExportOptions.kt.
struct ExportOptions: Codable, Hashable {
    var format = ExportFormat.jpeg
    var jpegQuality = 92
    var bitDepth = 8
    /// 0: full size.
    var longEdge = 0
    var colorSpace = ExportColorSpace.srgb
    var copyMetadata = true

    var effectiveBitDepth: Int { format == .jpeg ? 8 : (bitDepth == 16 ? 16 : 8) }

    /// `spektrafilm_io::resize::Fit::dimensions`: keeps the aspect, never enlarges.
    func outputDimensions(_ w: Int, _ h: Int) -> (Int, Int) {
        guard w > 0, h > 0, longEdge > 0 else { return (w, h) }
        let edge = max(w, h)
        if longEdge >= edge { return (w, h) }
        let scale = Double(longEdge) / Double(edge)
        func side(_ v: Int) -> Int { v == edge ? longEdge : max(1, Int((Double(v) * scale).rounded())) }
        return (side(w), side(h))
    }

    var fit: JSON? { longEdge > 0 ? .object(["long_edge": .number(Double(longEdge))]) : nil }

    var saveOptions: JSON {
        var o: [String: JSON] = [
            "jpeg_quality": .number(Double(min(max(jpegQuality, 1), 100))),
            "copy_metadata": .bool(copyMetadata),
            "color_space": .string(colorSpace.rawValue),
        ]
        if format != .jpeg { o["bit_depth"] = .number(Double(effectiveBitDepth)) }
        return .object(o)
    }
}

/// What the editor remembers between launches (Android's prefs).
enum Prefs {
    private static let d = UserDefaults.standard

    static func bool(_ key: String, _ fallback: Bool) -> Bool { d.object(forKey: key) as? Bool ?? fallback }
    static func string(_ key: String, _ fallback: String) -> String { d.string(forKey: key) ?? fallback }
    static func set(_ key: String, _ value: Any?) { d.set(value, forKey: key) }

    static func decode<T: Decodable>(_ key: String, as type: T.Type) -> T? {
        d.data(forKey: key).flatMap { try? JSONDecoder().decode(T.self, from: $0) }
    }

    static func encode<T: Encodable>(_ key: String, _ value: T) {
        d.set(try? JSONEncoder().encode(value), forKey: key)
    }
}

/// The edit as it was, kept across relaunches (Android SessionStore.kt), in
/// Application Support beside the photograph's copy.
struct SavedSession: Codable {
    var photoPath: String
    var photoName: String
    var raw: Bool
    var film: String
    var paper: String
    var params: JSON
    var crop: CropSettings
    var rotation: Int
    var flip: Bool
    var border: BorderSettings
    var matchEnabled: Bool
    var matchOffset: Double

    static var url: URL { Storage.support.appendingPathComponent("session.json") }

    /// The photograph's copy, under Application Support: the container's own
    /// path can change between installs and updates, so only the rest is kept.
    var photoURL: URL {
        let parts = photoPath.split(separator: "/")
        return Storage.support.appendingPathComponent(parts.suffix(2).joined(separator: "/"))
    }

    static func relative(_ url: URL) -> String { url.pathComponents.suffix(2).joined(separator: "/") }

    func save() throws {
        try JSONEncoder().encode(self).write(to: Self.url, options: .atomic)
    }

    static func load() -> SavedSession? {
        (try? Data(contentsOf: url)).flatMap { try? JSONDecoder().decode(SavedSession.self, from: $0) }
    }
}

enum Storage {
    /// Kept: the photograph's copy and the session.
    static var support: URL {
        let url = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    /// Made again when needed: previews, thumbnails, exports.
    static func cache(_ name: String) -> URL {
        let url = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0].appendingPathComponent(name)
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }
}
