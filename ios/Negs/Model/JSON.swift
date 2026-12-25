import Foundation

/// RuntimeParams and the engine's answers as values: comparable for undo and
/// render keys, edited by dotted paths as the web and Android apps do
/// (`film_render.grain.active`, `scanner.unsharp_mask.1`: numbers after a dot
/// index arrays).
enum JSON: Hashable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSON])
    case object([String: JSON])

    /// From JSONSerialization's values.
    init(foundation value: Any?) {
        switch value {
        case nil, is NSNull: self = .null
        case let n as NSNumber:
            if CFGetTypeID(n) == CFBooleanGetTypeID() { self = .bool(n.boolValue) } else { self = .number(n.doubleValue) }
        case let s as String: self = .string(s)
        case let a as [Any]: self = .array(a.map { JSON(foundation: $0) })
        case let o as [String: Any]: self = .object(o.mapValues { JSON(foundation: $0) })
        default: self = .null
        }
    }

    /// For JSONSerialization. Whole numbers go without a fraction (like
    /// Android's `json()` and desktop's `json::num`), so integer fields such
    /// as `film_render.halation.halation_n_bounces` accept them.
    var plain: Any {
        switch self {
        case .null: return NSNull()
        case .bool(let b): return b
        case .number(let d):
            if d.isFinite, d.rounded() == d, abs(d) < 9e15 { return Int64(d) }
            return d
        case .string(let s): return s
        case .array(let a): return a.map(\.plain)
        case .object(let o): return o.mapValues(\.plain)
        }
    }

    var number: Double? { if case .number(let d) = self { d } else { nil } }
    var bool: Bool? { if case .bool(let b) = self { b } else { nil } }
    var text: String? { if case .string(let s) = self { s } else { nil } }
    var object: [String: JSON]? { if case .object(let o) = self { o } else { nil } }
    var numbers: [Double] { if case .array(let a) = self { a.compactMap(\.number) } else { [] } }
    var isNull: Bool { self == .null }

    subscript(key: String) -> JSON? { object?[key] }

    /// The value at a dotted path; nil for missing or null.
    func at(_ path: String) -> JSON? {
        var node: JSON? = self
        for key in path.split(separator: ".") {
            switch node {
            case .object(let o): node = o[String(key)]
            case .array(let a):
                guard let i = Int(key), a.indices.contains(i) else { return nil }
                node = a[i]
            default: return nil
            }
        }
        return node == .null ? nil : node
    }

    /// A copy with `value` at a dotted path, making objects on the way.
    func with(_ path: String, _ value: JSON) -> JSON {
        Self.set(self, path.split(separator: ".").map(String.init)[...], value)
    }

    private static func set(_ node: JSON?, _ keys: ArraySlice<String>, _ value: JSON) -> JSON {
        guard let key = keys.first else { return value }
        let rest = keys.dropFirst()
        if case .array(var a) = node, let i = Int(key) {
            if a.indices.contains(i) { a[i] = set(a[i], rest, value) }
            return .array(a)
        }
        var o = node?.object ?? [:]
        o[key] = set(o[key], rest, value)
        return .object(o)
    }

    /// `saved` over `defaults`, object by object (a session from an older
    /// version gets fields added since).
    static func merged(_ defaults: JSON, _ saved: JSON) -> JSON {
        guard case .object(var d) = defaults, case .object(let s) = saved else { return saved }
        for (k, v) in s { d[k] = d[k].map { merged($0, v) } ?? v }
        return .object(d)
    }

    /// Rust defaults arrive as widened f32 values; slider edits are decimal.
    static func near(_ a: Double, _ b: Double) -> Bool { abs(a - b) <= 1e-6 * max(1, abs(b)) }

    static func same(_ a: JSON?, _ b: JSON?) -> Bool {
        if let x = a?.number, let y = b?.number { return near(x, y) }
        return (a ?? .null) == (b ?? .null)
    }
}

extension JSON: Codable {
    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let b = try? c.decode(Bool.self) { self = .bool(b) }
        else if let d = try? c.decode(Double.self) { self = .number(d) }
        else if let s = try? c.decode(String.self) { self = .string(s) }
        else if let a = try? c.decode([JSON].self) { self = .array(a) }
        else { self = .object(try c.decode([String: JSON].self)) }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .null: try c.encodeNil()
        case .bool(let b): try c.encode(b)
        case .number(let d): try c.encode(d)
        case .string(let s): try c.encode(s)
        case .array(let a): try c.encode(a)
        case .object(let o): try c.encode(o)
        }
    }
}

extension JSON: ExpressibleByBooleanLiteral, ExpressibleByFloatLiteral, ExpressibleByIntegerLiteral, ExpressibleByStringLiteral {
    init(booleanLiteral value: Bool) { self = .bool(value) }
    init(floatLiteral value: Double) { self = .number(value) }
    init(integerLiteral value: Int) { self = .number(Double(value)) }
    init(stringLiteral value: String) { self = .string(value) }
}
