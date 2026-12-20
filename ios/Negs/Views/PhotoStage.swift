import SwiftUI
import ImageIO

/// Border textures: the 120 frame from the engine's data, 35mm strips
/// rendered by the engine (`border_preview`) and kept in Caches.
@MainActor
@Observable
final class BorderTextures {
    private(set) var images: [String: CGImage] = [:]
    @ObservationIgnored private var loading: Set<String> = []

    func key(_ border: BorderSettings, film: String, size: (Int, Int)) -> String? {
        switch border.style {
        case .film: BorderLayout.filmTexture
        case .strip35: BorderLayout.filmFormat(size.0, size.1).map { BorderLayout.stripPath($0, film) }
        default: nil
        }
    }

    func want(_ key: String, editor: Editor) {
        guard images[key] == nil, !loading.contains(key), let engine = editor.engine else { return }
        loading.insert(key)
        let data = Bundle.main.resourceURL!.appendingPathComponent("data")
        let previewLongSide = editor.policy?.previewLongSide ?? 2048
        Task {
            defer { loading.remove(key) }
            if key.hasPrefix("borders/35mm/") {
                let parts = key.dropFirst("borders/35mm/".count).split(separator: "/")
                guard parts.count == 2 else { return }
                let format = String(parts[0]), film = String(parts[1].dropLast(".png".count))
                let cached = Storage.cache("borders").appendingPathComponent("\(format)_\(film).png")
                if let image = Self.load(cached) { images[key] = image; return }
                let strip = format == "full" ? 38.0 : 19.0
                let target = Double(min(max(previewLongSide * 3 / 4, 768), 1600))
                let pxPerMM = min(max(target / max(strip, 35), 16), 48)
                do {
                    _ = try await engine.call("border_preview", ["film": .string(film), "format": .string(format),
                                                                 "px_per_mm": .number(pxPerMM), "output": .string(cached.path)], urgent: false)
                    if let image = Self.load(cached) { images[key] = image; return }
                } catch {
                    print("border_preview \(format)/\(film): \(error.localizedDescription)")
                }
                if let image = Self.load(data.appendingPathComponent("borders/35mm/\(format)/generic.png")) { images[key] = image }
            } else if let image = Self.load(data.appendingPathComponent(key)) {
                images[key] = image
            }
        }
    }

    nonisolated static func load(_ url: URL) -> CGImage? {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
        let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceThumbnailMaxPixelSize: 2048,
                                        kCGImageSourceShouldCacheImmediately: true]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
    }
}

/// The photograph as it exports (Android Presentation.kt drawPresented):
/// straightened, cropped, flipped and turned to `out`, inside its border,
/// fitted to the view, with the vignette.
struct PresentedPhoto: View {
    let image: CGImage
    let crop: CropSettings
    let rotation: Int
    let flip: Bool
    let out: (Int, Int)
    let border: BorderSettings
    let texture: CGImage?
    let vignette: [Double]?

    var body: some View {
        GeometryReader { geo in
            let (w, h) = out
            let layout = border.shown(w, h) ? BorderLayout.of(border, w, h, texture: texture.map { ($0.width, $0.height) }) : nil
            let cw = Double(layout?.width ?? w), ch = Double(layout?.height ?? h)
            let fit = min(geo.size.width / cw, geo.size.height / ch)
            let left = (geo.size.width - cw * fit) / 2, top = (geo.size.height - ch * fit) / 2
            let photo = CGRect(x: left + Double(layout?.x ?? 0) * fit, y: top + Double(layout?.y ?? 0) * fit,
                               width: Double(w) * fit, height: Double(h) * fit)
            let vig = vignette ?? []
            let hasVignette = vig.count == 4 && abs(vig[0]) > 1e-6
            Canvas { ctx, _ in
                func rect(_ r: IRect) -> CGRect {
                    CGRect(x: left + Double(r.x) * fit, y: top + Double(r.y) * fit, width: Double(r.width) * fit, height: Double(r.height) * fit)
                }
                if let layout {
                    ctx.fill(Path(rect(IRect(x: 0, y: 0, width: layout.width, height: layout.height))), with: .color(rgb(layout.fill)))
                    ctx.fill(Path(rect(layout.frame)), with: .color(rgb(layout.mat)))
                    if let line = layout.line { ctx.fill(Path(rect(line)), with: .color(rgb(layout.lineColor))) }
                }
                var inner = ctx
                inner.clip(to: Path(photo))
                let (shown, t) = Crop.displayTransform(crop, rotation, Double(image.width), Double(image.height), editing: false, flip: flip)
                inner.transform = t.concatenating(CGAffineTransform(scaleX: photo.width / shown.0, y: photo.height / shown.1))
                    .concatenating(CGAffineTransform(translationX: photo.minX, y: photo.minY))
                inner.draw(Image(decorative: image, scale: 1), at: .zero, anchor: .topLeading)
                if let patch = layout?.patch, let texture {
                    drawPatch(&ctx, patch, rect(patch.rect), texture, fit: fit)
                }
            }
            .colorEffect(ShaderLibrary.vignette(.float4(photo.minX, photo.minY, photo.width, photo.height),
                                                .float4(vig.count == 4 ? vig[0] : 0, vig.count == 4 ? vig[1] : 0,
                                                        vig.count == 4 ? vig[2] : 0, vig.count == 4 ? vig[3] : 0)),
                         isEnabled: hasVignette)
        }
    }

    private func rgb(_ v: Int) -> Color {
        Color(.sRGB, red: Double((v >> 16) & 255) / 255, green: Double((v >> 8) & 255) / 255, blue: Double(v & 255) / 255)
    }

    private func drawPatch(_ ctx: inout GraphicsContext, _ patch: BorderPatch, _ r: CGRect, _ texture: CGImage, fit: Double) {
        var c = ctx
        c.translateBy(x: r.minX, y: r.minY)
        var dw = r.width, dh = r.height
        // Turned: a quarter anticlockwise, as film35.rs's Renderer turns it.
        if patch.turned {
            c.translateBy(x: 0, y: r.height)
            c.rotate(by: .degrees(-90))
            swap(&dw, &dh)
        }
        if patch.kind == 2 {
            c.draw(Image(decorative: texture, scale: 1), in: CGRect(x: 0, y: 0, width: dw, height: dh))
            return
        }
        // Nine patches: corners `pad` output pixels, edges and centre stretched.
        let tw = Double(texture.width), th = Double(texture.height)
        let pad = Double(patch.pad) * fit
        let tp = Double(patch.pad) / patch.scale
        let xs = [(0, tp, 0, pad), (tp, tw - 2 * tp, pad, dw - 2 * pad), (tw - tp, tp, dw - pad, pad)]
        let ys = [(0, tp, 0, pad), (tp, th - 2 * tp, pad, dh - 2 * pad), (th - tp, tp, dh - pad, pad)]
        for x in xs {
            for y in ys where x.1 > 0 && y.1 > 0 && x.3 > 0 && y.3 > 0 {
                guard let piece = texture.cropping(to: CGRect(x: x.0, y: y.0, width: x.1, height: y.1).integral) else { continue }
                c.draw(Image(decorative: piece, scale: 1), in: CGRect(x: x.2, y: y.2, width: x.3, height: y.3))
            }
        }
    }
}

/// Where crop mode puts the whole photograph: the turned photograph fitted
/// to the view; `scale` is points per photograph pixel.
struct CropFrame {
    let rect: CGRect
    let scale: Double

    init(size: CGSize, session: CropSession, inset: Double = 24) {
        let (pw, ph) = session.photo
        let area = CGRect(origin: .zero, size: size).insetBy(dx: inset, dy: inset)
        scale = min(area.width / pw, area.height / ph)
        let w = pw * scale, h = ph * scale
        rect = CGRect(x: area.midX - w / 2, y: area.midY - h / 2, width: w, height: h)
    }

    func toView(_ p: Pt) -> CGPoint { CGPoint(x: rect.minX + p.x * scale, y: rect.minY + p.y * scale) }
    func toView(_ r: CropRect) -> CGRect { CGRect(x: rect.minX + r.x * scale, y: rect.minY + r.y * scale, width: r.width * scale, height: r.height * scale) }
    func toPhoto(_ p: CGPoint) -> Pt { Pt(x: (p.x - rect.minX) / scale, y: (p.y - rect.minY) / scale) }
}

/// Crop mode (crop-editor.js): the whole photograph straightened and turned,
/// darkened outside the crop, with corners and thirds; drag a corner or edge
/// to resize, inside to move.
struct CropStage: View {
    let image: CGImage
    @Bindable var session: CropSession
    @State private var grab: (handle: (Int, Int), start: CropRect, origin: Pt)?
    /// The handle under a hovering trackpad pointer or Apple Pencil tip, so
    /// it shows what a touch there would grab.
    @State private var hover: (Int, Int)?

    var body: some View {
        GeometryReader { geo in
            let frame = CropFrame(size: geo.size, session: session)
            Canvas { ctx, _ in
                var photo = ctx
                let s = session.settings
                let (shown, t) = Crop.displayTransform(s, session.rotation, Double(image.width), Double(image.height), editing: true, flip: session.flip)
                photo.transform = t.concatenating(CGAffineTransform(scaleX: frame.rect.width / shown.0, y: frame.rect.height / shown.1))
                    .concatenating(CGAffineTransform(translationX: frame.rect.minX, y: frame.rect.minY))
                photo.draw(Image(decorative: image, scale: 1), at: .zero, anchor: .topLeading)

                let (pw, ph) = session.photo
                let corners = CropRect(x: 0, y: 0, width: pw, height: ph).corners
                    .map { frame.toView(Crop.turn($0, session.displayAngle, Pt(x: pw / 2, y: ph / 2))) }
                let c = frame.toView(session.shown)
                var shade = Path()
                shade.addLines(corners)
                shade.closeSubpath()
                var outside = ctx
                outside.clip(to: Path(c), options: .inverse)
                outside.fill(shade, with: .color(.black.opacity(0.6)))
                let lines = session.intended != nil ? 9 : session.dragging ? 3 : 0
                for i in 1..<max(lines, 1) {
                    let x = c.minX + c.width * Double(i) / Double(lines), y = c.minY + c.height * Double(i) / Double(lines)
                    var p = Path()
                    p.move(to: CGPoint(x: x, y: c.minY)); p.addLine(to: CGPoint(x: x, y: c.maxY))
                    p.move(to: CGPoint(x: c.minX, y: y)); p.addLine(to: CGPoint(x: c.maxX, y: y))
                    ctx.stroke(p, with: .color(.white.opacity(0.5)), lineWidth: 0.5)
                }
                ctx.stroke(Path(c), with: .color(.white), lineWidth: 1)
                let length = min(22, c.width / 2, c.height / 2)
                var marks = Path()
                for (x, y, dx, dy) in [(c.minX, c.minY, 1.0, 1.0), (c.maxX, c.minY, -1.0, 1.0), (c.minX, c.maxY, 1.0, -1.0), (c.maxX, c.maxY, -1.0, -1.0)] {
                    marks.move(to: CGPoint(x: x + dx * length, y: y))
                    marks.addLine(to: CGPoint(x: x, y: y))
                    marks.addLine(to: CGPoint(x: x, y: y + dy * length))
                }
                ctx.stroke(marks, with: .color(.white), style: StrokeStyle(lineWidth: 3, lineCap: .square))
                if grab == nil, let (hx, hy) = hover {
                    let tint = Color.accentColor
                    if hx == 0 && hy == 0 {
                        ctx.stroke(Path(c), with: .color(tint), lineWidth: 2)
                    } else if hx != 0 && hy != 0 {
                        let x = hx < 0 ? c.minX : c.maxX, y = hy < 0 ? c.minY : c.maxY
                        var corner = Path()
                        corner.move(to: CGPoint(x: x - Double(hx) * length, y: y))
                        corner.addLine(to: CGPoint(x: x, y: y))
                        corner.addLine(to: CGPoint(x: x, y: y - Double(hy) * length))
                        ctx.stroke(corner, with: .color(tint), style: StrokeStyle(lineWidth: 5, lineCap: .square))
                    } else {
                        var edge = Path()
                        if hx != 0 {
                            let x = hx < 0 ? c.minX : c.maxX
                            edge.move(to: CGPoint(x: x, y: c.minY)); edge.addLine(to: CGPoint(x: x, y: c.maxY))
                        } else {
                            let y = hy < 0 ? c.minY : c.maxY
                            edge.move(to: CGPoint(x: c.minX, y: y)); edge.addLine(to: CGPoint(x: c.maxX, y: y))
                        }
                        ctx.stroke(edge, with: .color(tint), lineWidth: 3)
                    }
                }
            }
            .contentShape(Rectangle())
            .onContinuousHover { phase in
                switch phase {
                case .active(let at):
                    hover = Crop.handleAt(frame.toPhoto(at), session.shown, edge: 22 / frame.scale, corner: 44 / frame.scale)
                case .ended:
                    hover = nil
                }
            }
            .gesture(DragGesture(minimumDistance: 0)
                .onChanged { drag in
                    let p = frame.toPhoto(drag.location)
                    if grab == nil {
                        let start = session.shown
                        guard let h = Crop.handleAt(frame.toPhoto(drag.startLocation), start, edge: 22 / frame.scale, corner: 44 / frame.scale) else { return }
                        grab = (h, start, frame.toPhoto(drag.startLocation))
                        session.dragging = true
                    }
                    guard let g = grab else { return }
                    let (pw, ph) = session.photo
                    let bounds = CropRect(x: 0, y: 0, width: pw, height: ph)
                    let target: CropRect
                    if g.handle == (0, 0) {
                        target = Crop.move(g.start, p.x - g.origin.x, p.y - g.origin.y, bounds)
                    } else {
                        target = Crop.resize(g.start, handle: g.handle, point: p, ratio: session.ratio, bounds: bounds, minimum: 48 / frame.scale)
                    }
                    session.shown = Crop.constrain(session.shown, target, session.displayAngle, session.photo)
                }
                .onEnded { _ in
                    grab = nil
                    session.dragging = false
                })
        }
    }
}
