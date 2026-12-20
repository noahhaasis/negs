import Foundation
import CoreGraphics
import Observation

/// Presentation geometry (Android Crop.kt, from web/crop.js and
/// spektrafilm-io's crop.rs). Coordinates are y-down; settings stay in the
/// unrotated frame. Neither a crop nor a turn changes what the film develops.
struct Pt: Hashable { var x, y: Double }

struct CropRect: Hashable {
    var x, y, width, height: Double
    var right: Double { x + width }
    var bottom: Double { y + height }
    var center: Pt { Pt(x: x + width / 2, y: y + height / 2) }
    var corners: [Pt] { [Pt(x: x, y: y), Pt(x: right, y: y), Pt(x: right, y: bottom), Pt(x: x, y: bottom)] }
}

/// The crop as the engine takes it (fractions of the photograph) and the editor's aspect choice.
struct CropSettings: Codable, Hashable {
    var x = 0.0, y = 0.0, width = 1.0, height = 1.0, angle = 0.0
    var aspect = "original"
    var customW = 5.0, customH = 4.0

    var rect: CropRect { CropRect(x: x, y: y, width: width, height: height) }
    func with(_ r: CropRect) -> CropSettings {
        var c = self
        c.x = r.x; c.y = r.y; c.width = r.width; c.height = r.height
        return c
    }
    var isFull: Bool { angle == 0 && x == 0 && y == 0 && width == 1 && height == 1 }

    /// spektrafilm-io's Crop.
    var json: JSON { .object(["x": .number(x), "y": .number(y), "width": .number(width), "height": .number(height), "angle": .number(angle)]) }
}

enum Crop {
    static let aspects: [(String, String)] = [
        ("original", "Original"), ("freeform", "Freeform"), ("square", "Square · 6×6"), ("16:9", "16:9"),
        ("3:2", "3:2 · 35mm"), ("4:3", "4:3 · 645"), ("5:4", "5:4 · 4×5"), ("7:5", "7:5 · 5×7"), ("custom", "Custom"),
    ]

    static func clamp(_ v: Double, _ lo: Double, _ hi: Double) -> Double { min(max(v, lo), max(lo, hi)) }
    static func turns(_ n: Int) -> Int { ((n % 4) + 4) % 4 }

    static func shown(_ rect: CropRect, _ rotation: Int, flip: Bool = false) -> CropRect {
        var r = flip ? CropRect(x: 1 - rect.x - rect.width, y: rect.y, width: rect.width, height: rect.height) : rect
        for _ in 0..<turns(rotation) { r = CropRect(x: 1 - r.y - r.height, y: r.x, width: r.height, height: r.width) }
        return r
    }

    static func unrotated(_ r: CropRect, _ rotation: Int, flip: Bool = false) -> CropRect {
        let u = shown(r, -rotation)
        return flip ? CropRect(x: 1 - u.x - u.width, y: u.y, width: u.width, height: u.height) : u
    }

    static func turnedSize(_ w: Double, _ h: Double, _ rotation: Int) -> (Double, Double) { turns(rotation) % 2 == 1 ? (h, w) : (w, h) }

    /// The crop in pixels of a `w` × `h` photograph, rounded as the exporter rounds it.
    static func pixels(_ c: CropSettings, _ w: Int, _ h: Int) -> CropRect {
        if c.angle != 0 {
            return CropRect(x: c.x * Double(w), y: c.y * Double(h),
                            width: Double(max(1, Int((c.width * Double(w)).rounded()))), height: Double(max(1, Int((c.height * Double(h)).rounded()))))
        }
        func edge(_ f: Double, _ n: Int) -> Int { min(max(Int((f * Double(n)).rounded()), 0), n) }
        let x1 = min(max(edge(c.x + c.width, w), edge(c.x, w) + 1), w)
        let y1 = min(max(edge(c.y + c.height, h), edge(c.y, h) + 1), h)
        let x0 = min(edge(c.x, w), x1 - 1)
        let y0 = min(edge(c.y, h), y1 - 1)
        return CropRect(x: Double(x0), y: Double(y0), width: Double(x1 - x0), height: Double(y1 - y0))
    }

    /// The size a crop and turn give a `w` × `h` photograph.
    static func outputSize(_ c: CropSettings, _ rotation: Int, _ w: Int, _ h: Int) -> (Int, Int) {
        let r = pixels(c, w, h)
        let (tw, th) = turnedSize(r.width, r.height, rotation)
        return (Int(tw.rounded()), Int(th.rounded()))
    }

    static func turn(_ p: Pt, _ angle: Double, _ c: Pt) -> Pt {
        let a = angle * .pi / 180, s = sin(a), co = cos(a)
        let x = p.x - c.x, y = p.y - c.y
        return Pt(x: c.x + x * co - y * s, y: c.y + x * s + y * co)
    }

    static func fits(_ r: CropRect, _ angle: Double, _ photo: (Double, Double)) -> Bool {
        let (w, h) = photo
        let c = Pt(x: w / 2, y: h / 2)
        let eps = 1e-6 * max(max(w, h), 1)
        return r.corners.allSatisfy { p in
            let q = turn(p, -angle, c)
            return q.x >= -eps && q.y >= -eps && q.x <= w + eps && q.y <= h + eps
        }
    }

    static func constrain(_ start: CropRect, _ target: CropRect, _ angle: Double, _ photo: (Double, Double)) -> CropRect {
        if fits(target, angle, photo) { return target }
        if !fits(start, angle, photo) { return start }
        func lerp(_ t: Double) -> CropRect {
            CropRect(x: start.x + (target.x - start.x) * t, y: start.y + (target.y - start.y) * t,
                     width: start.width + (target.width - start.width) * t, height: start.height + (target.height - start.height) * t)
        }
        var lo = 0.0, hi = 1.0
        for _ in 0..<24 {
            let mid = (lo + hi) / 2
            if fits(lerp(mid), angle, photo) { lo = mid } else { hi = mid }
        }
        return lerp(lo)
    }

    /// The largest copy of `r` around its centre (or nearer the photo's) that stays on the turned photograph.
    static func inscribe(_ r: CropRect, _ angle: Double, _ photo: (Double, Double)) -> CropRect {
        let (w, h) = photo
        let c = Pt(x: w / 2, y: h / 2)
        let mid = r.center
        let half = CropRect(x: -r.width / 2, y: -r.height / 2, width: r.width, height: r.height).corners.map { turn($0, -angle, Pt(x: 0, y: 0)) }
        let candidates: [(Pt, Double)] = (0...20).map { i in
            let m = Pt(x: mid.x + (c.x - mid.x) * Double(i) / 20, y: mid.y + (c.y - mid.y) * Double(i) / 20)
            let q = turn(m, -angle, c)
            var s = q.x < 0 || q.y < 0 || q.x > w || q.y > h ? 0.0 : 1.0
            for v in half {
                if v.x > 0 { s = min(s, (w - q.x) / v.x) } else if v.x < 0 { s = min(s, q.x / -v.x) }
                if v.y > 0 { s = min(s, (h - q.y) / v.y) } else if v.y < 0 { s = min(s, q.y / -v.y) }
            }
            return (m, max(s, 0))
        }
        let best = candidates.map(\.1).max() ?? 0
        if best == 0 { return r }
        let (m, s) = candidates.first { $0.1 >= best * 0.98 }!
        return CropRect(x: m.x - r.width * s / 2, y: m.y - r.height * s / 2, width: r.width * s, height: r.height * s)
    }

    static func move(_ r: CropRect, _ dx: Double, _ dy: Double, _ b: CropRect) -> CropRect {
        var m = r
        m.x = clamp(r.x + dx, b.x, b.right - r.width)
        m.y = clamp(r.y + dy, b.y, b.bottom - r.height)
        return m
    }

    static func resize(_ r: CropRect, handle: (Int, Int), point: Pt, ratio: Double?, bounds b: CropRect, minimum: Double) -> CropRect {
        let (hx, hy) = handle
        let p = Pt(x: clamp(point.x, b.x, b.right), y: clamp(point.y, b.y, b.bottom))
        let anchor = Pt(x: hx < 0 ? r.right : r.x, y: hy < 0 ? r.bottom : r.y)
        let roomW = hx > 0 ? b.right - anchor.x : hx < 0 ? anchor.x - b.x : b.width
        let roomH = hy > 0 ? b.bottom - anchor.y : hy < 0 ? anchor.y - b.y : b.height
        let pulledW = max(Double(hx) * (p.x - anchor.x), 0)
        let pulledH = max(Double(hy) * (p.y - anchor.y), 0)
        var width = r.width, height = r.height
        if let ratio {
            width = min(max(hx != 0 ? pulledW : 0, hy != 0 ? pulledH * ratio : 0, minimum, minimum * ratio), roomW, roomH * ratio)
            height = width / ratio
        } else {
            if hx != 0 { width = clamp(pulledW, min(minimum, roomW), roomW) }
            if hy != 0 { height = clamp(pulledH, min(minimum, roomH), roomH) }
        }
        func origin(_ hh: Int, _ a: Double, _ n: Double, _ mid: Double, _ lo: Double, _ hi: Double) -> Double {
            hh > 0 ? a : hh < 0 ? a - n : clamp(mid - n / 2, lo, hi - n)
        }
        return CropRect(x: origin(hx, anchor.x, width, r.center.x, b.x, b.right),
                        y: origin(hy, anchor.y, height, r.center.y, b.y, b.bottom), width: width, height: height)
    }

    /// Which corner or edge a touch at `p` takes ((0, 0): inside, to move), or nil.
    static func handleAt(_ p: Pt, _ r: CropRect, edge: Double, corner: Double) -> (Int, Int)? {
        let reach = min(corner, r.width / 3, r.height / 3)
        if p.x < r.x - edge || p.x > r.right + edge || p.y < r.y - edge || p.y > r.bottom + edge { return nil }
        func side(_ v: Double, _ lo: Double, _ hi: Double, _ tolerance: Double) -> Int {
            abs(v - lo) <= tolerance ? -1 : abs(v - hi) <= tolerance ? 1 : 0
        }
        let x = side(p.x, r.x, r.right, reach), y = side(p.y, r.y, r.bottom, reach)
        if x != 0 && y != 0 { return (x, y) }
        return (side(p.x, r.x, r.right, edge), side(p.y, r.y, r.bottom, edge))
    }

    /// Bitmap pixels → the displayed picture's pixels: straightened about the
    /// centre, cut to the crop (the whole photograph while `editing`),
    /// mirrored if `flip`, turned clockwise `rotation` quarter turns
    /// (`ImageBuf::flipped_rotated_cw`). Returns the shown size and the map.
    static func displayTransform(_ c: CropSettings, _ rotation: Int, _ w: Double, _ h: Double,
                                 editing: Bool, flip: Bool) -> ((Double, Double), CGAffineTransform) {
        let r = editing ? CropRect(x: 0, y: 0, width: w, height: h) : CropRect(x: c.x * w, y: c.y * h, width: c.width * w, height: c.height * h)
        // Applied in order, as Android's postX calls.
        var t = CGAffineTransform(translationX: -w / 2, y: -h / 2)
            .concatenating(CGAffineTransform(rotationAngle: c.angle * .pi / 180))
            .concatenating(CGAffineTransform(translationX: w / 2 - r.x, y: h / 2 - r.y))
        if flip { t = t.concatenating(CGAffineTransform(scaleX: -1, y: 1)).concatenating(CGAffineTransform(translationX: r.width, y: 0)) }
        switch turns(rotation) {
        case 1: t = t.concatenating(CGAffineTransform(rotationAngle: .pi / 2)).concatenating(CGAffineTransform(translationX: r.height, y: 0))
        case 2: t = t.concatenating(CGAffineTransform(rotationAngle: .pi)).concatenating(CGAffineTransform(translationX: r.width, y: r.height))
        case 3: t = t.concatenating(CGAffineTransform(rotationAngle: 3 * .pi / 2)).concatenating(CGAffineTransform(translationX: 0, y: r.width))
        default: break
        }
        return (turnedSize(r.width, r.height, rotation), t)
    }
}

/// A crop under way (crop.js Session): the settings while they're edited,
/// shown in the turned (and flipped) frame.
@Observable
final class CropSession {
    var settings: CropSettings
    private(set) var rotation: Int
    private(set) var flip: Bool
    private(set) var portrait = false
    /// The crop a straightening began from, kept until it ends.
    var intended: CropRect?
    /// A drag is under way: thirds show.
    var dragging = false
    private let sourceW: Double, sourceH: Double

    init(_ start: CropSettings, sourceW: Int, sourceH: Int, rotation: Int, flip: Bool) {
        settings = start
        self.sourceW = Double(sourceW)
        self.sourceH = Double(sourceH)
        self.rotation = rotation
        self.flip = flip
        let s = shown
        portrait = s.height > s.width
        if settings.aspect == "custom" && (settings.customH > settings.customW) != portrait { swapCustom() }
    }

    var photo: (Double, Double) { Crop.turnedSize(sourceW, sourceH, rotation) }

    /// The straightening angle in the displayed (flipped, turned) frame.
    var displayAngle: Double { flip ? -settings.angle : settings.angle }

    /// The crop in the turned (and flipped) photograph's pixels.
    var shown: CropRect {
        get {
            let r = Crop.shown(settings.rect, rotation, flip: flip)
            let (w, h) = photo
            return CropRect(x: r.x * w, y: r.y * h, width: r.width * w, height: r.height * h)
        }
        set {
            let (w, h) = photo
            settings = settings.with(Crop.unrotated(CropRect(x: newValue.x / w, y: newValue.y / h, width: newValue.width / w, height: newValue.height / h),
                                                    rotation, flip: flip))
        }
    }

    var ratio: Double? {
        let s = settings
        if s.aspect == "freeform" { return nil }
        if s.aspect == "custom" { return s.customW / s.customH }
        let (w, h) = photo
        let r: Double
        switch s.aspect {
        case "original": r = max(w, h) / min(w, h)
        case "square": r = 1
        default:
            let parts = s.aspect.split(separator: ":").compactMap { Double($0) }
            r = parts.count == 2 ? parts[0] / parts[1] : 1
        }
        return portrait ? 1 / r : r
    }

    private func swapCustom() { (settings.customW, settings.customH) = (settings.customH, settings.customW) }

    func refit() {
        guard let ratio else { return }
        let (pw, ph) = photo
        let mid = shown.center
        let width = min(pw, ph * ratio)
        let height = width / ratio
        shown = Crop.inscribe(CropRect(x: Crop.clamp(mid.x - width / 2, 0, pw - width), y: Crop.clamp(mid.y - height / 2, 0, ph - height),
                                       width: width, height: height), displayAngle, photo)
    }

    func choose(_ aspect: String) {
        settings.aspect = aspect
        if aspect == "original" { portrait = photo.1 > photo.0 }
        refit()
    }

    func orient(portrait: Bool) {
        self.portrait = portrait
        if settings.aspect == "custom" && (settings.customH > settings.customW) != portrait { swapCustom() }
        refit()
    }

    func setCustom(_ index: Int, _ value: Double) {
        let v = Crop.clamp(value, 0.1, 1000)
        if index == 0 { settings.customW = v } else { settings.customH = v }
        refit()
    }

    func rotate(_ n: Int) {
        rotation = Crop.turns(rotation + n)
        if Crop.turns(n) % 2 == 1 {
            portrait.toggle()
            swapCustom()
        }
        intended = nil
    }

    func toggleFlip() {
        flip.toggle()
        intended = nil
    }

    func straighten(_ angle: Double) {
        let start = intended ?? shown
        intended = start
        let a = Crop.clamp((angle * 10).rounded() / 10, -45, 45)
        settings.angle = a
        shown = Crop.inscribe(start, displayAngle, photo)
    }

    func endStraighten() { intended = nil }

    func reset() {
        settings = CropSettings(aspect: settings.aspect == "custom" ? "custom" : "original", customW: settings.customW, customH: settings.customH)
        settings.aspect = "original"
        portrait = photo.1 > photo.0
        intended = nil
    }

    func committed() -> CropSettings {
        var s = settings
        if s.angle == 0 && abs(s.x) < 1e-3 && abs(s.y) < 1e-3 && abs(s.x + s.width - 1) < 1e-3 && abs(s.y + s.height - 1) < 1e-3 {
            s.x = 0; s.y = 0; s.width = 1; s.height = 1
        }
        return s
    }
}
