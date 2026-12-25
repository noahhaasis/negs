import Foundation

/// web/border.js STYLES, in macOS BorderStyle's order; the raw value is the exporter's name.
enum BorderStyle: String, CaseIterable, Codable, Hashable {
    case solid = "white", film = "film", keyline = "keyline", strip35 = "35mm"

    var title: String {
        switch self {
        case .solid: "Solid"
        case .film: "Film"
        case .keyline: "Keyline"
        case .strip35: "35mm"
        }
    }
}

enum BorderField: String, Hashable { case enabled, style, width, line, color, lineColor, filmWidth, instagram, export }

/// The presentation border (Android Border.kt): outside the edit's params, so
/// it never renders the film. Widths are fractions of the photograph's long
/// edge; colours 0xRRGGBB.
struct BorderSettings: Codable, Hashable {
    var enabled = false
    var style = BorderStyle.solid
    var export = true
    var instagram = false
    var width = 0.03
    var filmWidth = 0.0
    var line = 0.004
    var color = 0xFFFFFF
    var lineColor = 0x000000

    /// The 35mm strip needs a 3:2 or 3:4 photograph.
    func fits(_ w: Int, _ h: Int) -> Bool {
        guard style == .strip35 else { return true }
        return BorderLayout.filmFormat(w, h) != nil
    }

    func shown(_ w: Int, _ h: Int) -> Bool { enabled && fits(w, h) }
    func exported(_ w: Int, _ h: Int) -> Bool { export && shown(w, h) }

    /// The exporter's BorderOptions.
    var options: JSON {
        var o: [String: JSON] = ["line": .number(line), "color": .string(Self.hex(color)), "line_color": .string(Self.hex(lineColor))]
        switch style {
        case .solid, .keyline: o["width"] = .number(width)
        case .film: o["width"] = .number(filmWidth)
        case .strip35: break
        }
        return .object(o)
    }

    static func hex(_ rgb: Int) -> String { String(format: "#%06x", rgb & 0xFFFFFF) }
    /// macOS's mat colours: white, paper, grey, black.
    static let swatches = [0xFFFFFF, 0xF2EEE6, 0x808080, 0x000000]
}

struct IRect: Hashable {
    var x, y, width, height: Int
    func moved(_ dx: Int, _ dy: Int) -> IRect { IRect(x: x + dx, y: y + dy, width: width, height: height) }
}

/// The texture drawn over the photograph: the 120 frame as nine patches
/// (`kind` 1) or the 35mm strip whole (2), turned a quarter anticlockwise
/// when `turned`.
struct BorderPatch: Hashable {
    let kind: Int
    var rect: IRect
    let turned: Bool
    let pad: Int
    let scale: Double
}

/// Where a border puts everything around a `w` × `h` photograph (web/border.js
/// layout, after border.rs and film35.rs).
struct BorderLayout {
    let width, height, x, y: Int
    let frame: IRect
    let line: IRect?
    let patch: BorderPatch?
    let fill, mat, lineColor: Int

    static let filmTexture = "borders/film.png"

    /// "full" (3:2), "half" (3:4) or nil, within 1%.
    static func filmFormat(_ w: Int, _ h: Int) -> String? {
        let ratio = Double(max(w, h)) / Double(max(1, min(w, h)))
        if abs(ratio / 1.5 - 1) <= 0.01 { return "full" }
        if abs(ratio / (4.0 / 3.0) - 1) <= 0.01 { return "half" }
        return nil
    }

    static func stripPath(_ format: String, _ film: String) -> String { "borders/35mm/\(format)/\(film).png" }

    private static func margin(_ w: Int, _ h: Int, _ f: Double) -> Int { Int(floor(Double(max(w, h)) * f)) }
    private static func keyline(_ w: Int, _ h: Int, _ f: Double) -> Int { max(1, Int((Double(max(w, h)) * f).rounded())) }

    private static let filmWidthMM = 35.0, gateHeight = 24.0, perfPitch = 4.75
    private static func stripSize(_ format: String) -> (Double, Double) { format == "full" ? (8 * perfPitch, 36) : (4 * perfPitch, 18) }
    private static func stripTurned(_ format: String, _ w: Int, _ h: Int) -> Bool { (stripSize(format).1 > gateHeight) != (w > h) }
    private static func stripCanvas(_ format: String, _ w: Int, _ h: Int) -> (Int, Int) {
        let (length, gate) = stripSize(format)
        var tw = length, th = filmWidthMM, ww = gate / length, wh = gateHeight / filmWidthMM
        if stripTurned(format, w, h) { swap(&tw, &th); swap(&ww, &wh) }
        let k = max(Double(w) / (ww * tw), Double(h) / (wh * th))
        return (Int((tw * k).rounded()), Int((th * k).rounded()))
    }

    private static func instagramCanvas(_ w: Int, _ h: Int, _ style: BorderStyle) -> (Int, Int) {
        let m = style == .film || style == .strip35 ? margin(w, h, 0.03) : 0
        let cw = w + 2 * m, ch = h + 2 * m
        return cw * 4 > ch * 3 ? (cw, Int(ceil(Double(cw) * 4 / 3))) : (Int(ceil(Double(ch) * 3 / 4)), ch)
    }

    /// `texture`: the texture's size once loaded. Without the strip's, the
    /// 35mm canvas is the photograph alone until it loads.
    static func of(_ b: BorderSettings, _ w: Int, _ h: Int, texture: (Int, Int)?) -> BorderLayout {
        var width: Int, height: Int, x: Int, y: Int
        var line: IRect?
        var patch: BorderPatch?
        switch b.style {
        case .solid, .keyline:
            let m = margin(w, h, b.width)
            let l = b.style == .keyline ? keyline(w, h, b.line) : 0
            width = w + 2 * (m + l); height = h + 2 * (m + l); x = m + l; y = m + l
            if l > 0 { line = IRect(x: m, y: m, width: w + 2 * l, height: h + 2 * l) }
        case .film:
            let short = min(w, h)
            let inset = max(1, Int((Double(short) * 0.003).rounded()))
            let pad = max(2, Int((Double(short) * 0.025).rounded()))
            let extra = margin(w, h, b.filmWidth)
            let iw = w + 2 * inset, ih = h + 2 * inset
            width = iw + 2 * extra; height = ih + 2 * extra; x = inset + extra; y = inset + extra
            if let t = texture {
                let scale = Double(min(iw, ih)) / Double(min(t.0, t.1))
                patch = BorderPatch(kind: 1, rect: IRect(x: extra, y: extra, width: iw, height: ih), turned: h > w, pad: pad, scale: scale)
            }
        case .strip35:
            if texture != nil, let format = filmFormat(w, h) {
                let (cw, ch) = stripCanvas(format, w, h)
                width = cw; height = ch; x = (cw - w) / 2; y = (ch - h) / 2
                patch = BorderPatch(kind: 2, rect: IRect(x: 0, y: 0, width: cw, height: ch), turned: stripTurned(format, w, h), pad: 0, scale: 0)
            } else {
                width = w; height = h; x = 0; y = 0
            }
        }
        var frame = IRect(x: 0, y: 0, width: width, height: height)
        let film = b.style == .film || b.style == .strip35
        let mat = film ? 0x000000 : b.color
        var fill = mat
        if b.instagram {
            let (iw, ih) = instagramCanvas(width, height, b.style)
            let dx = (iw - width) / 2, dy = (ih - height) / 2
            frame = frame.moved(dx, dy)
            line = line?.moved(dx, dy)
            if let p = patch { patch?.rect = p.rect.moved(dx, dy) }
            width = iw; height = ih; x += dx; y += dy
            fill = film ? 0xFFFFFF : mat
        }
        return BorderLayout(width: width, height: height, x: x, y: y, frame: frame, line: line, patch: patch,
                            fill: fill, mat: mat, lineColor: b.lineColor)
    }
}
