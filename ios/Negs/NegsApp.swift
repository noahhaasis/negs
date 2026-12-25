import SwiftUI
import UIKit
import UniformTypeIdentifiers
import Metal
import ImageIO
import os

@main
struct NegsApp: App {
    var body: some Scene {
        // `-spike` runs the phase 2 measurements instead of the editor.
        WindowGroup {
            if ProcessInfo.processInfo.arguments.contains("-spike") { SpikeView() } else { EditorView() }
        }
        .commands { EditorCommands() }
    }
}

/// Phase 2 of docs/ios-app-plan.md: Android's memory policy in-process, and
/// the peak footprint of opening, editing and exporting large RAWs.
///
/// Runs the bundled sample, then every RAW in the app's Documents folder
/// (Files › On My iPhone › Negs, Finder, or `devicectl device copy to`), then
/// whatever "Choose RAWs" picks. Each step is logged to Documents/phase2.log
/// before it runs, so a run that iOS kills still shows where.
@MainActor
final class Spike: ObservableObject {
    @Published var image: UIImage?
    @Published var lines: [String] = ["Starting the engine…"]
    @Published var busy = true

    private let launched = Date()
    private var engine: Engine?
    private var policy: MemoryPolicy?
    private var defaults: Any = [:]
    private let log = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("phase2.log")

    func say(_ line: String) {
        lines.append(line)
        print("NEGS-SPIKE \(line)")
        let stamped = "\(ISO8601DateFormatter().string(from: Date())) \(line)\n"
        if let handle = try? FileHandle(forWritingTo: log) {
            handle.seekToEndOfFile(); handle.write(Data(stamped.utf8)); try? handle.close()
        } else {
            try? Data(stamped.utf8).write(to: log)
        }
    }

    func start(screenLongSide: Int) async {
        lines = []
        say("— launch \(Self.model()), screen \(screenLongSide) px")
        let policy = MemoryPolicy.measure(screenLongSide: screenLongSide)
        policy.apply()
        self.policy = policy
        say("Policy: \(policy.summary)")
        do {
            let resources = Bundle.main.resourceURL!
            let engine = try Engine(dataDirectory: resources.appendingPathComponent("data"))
            self.engine = engine
            let catalog = try await engine.callAny("catalog")
            defaults = catalog["defaults"] ?? [:]
            var inputs = [resources.appendingPathComponent("DSC_2498.dng")]
            let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
            let found = (try? FileManager.default.contentsOfDirectory(at: documents, includingPropertiesForKeys: nil)) ?? []
            inputs += found.filter { UTType(filenameExtension: $0.pathExtension)?.conforms(to: .rawImage) == true }
                .sorted { $0.lastPathComponent < $1.lastPathComponent }
            for input in inputs { await measure(input) }
            say("Done. Kernel peak since launch \(Footprint.mib(Footprint.now().peak)) MiB")
        } catch {
            say("Failed: \(error.localizedDescription)")
        }
        busy = false
    }

    func measure(picked urls: [URL]) async {
        busy = true
        for url in urls {
            let scoped = url.startAccessingSecurityScopedResource()
            await measure(url)
            if scoped { url.stopAccessingSecurityScopedResource() }
        }
        say("Done. Kernel peak since launch \(Footprint.mib(Footprint.now().peak)) MiB")
        busy = false
    }

    /// Open (quick, then settled preview), edit (film and exposure), and a
    /// full-resolution tiled export, as Android's editor sends them.
    private func measure(_ input: URL) async {
        guard let engine, let policy else { return }
        let size = (try? input.resourceValues(forKeys: [.fileSizeKey]).fileSize).map { $0 >> 20 } ?? 0
        say("== \(input.lastPathComponent) (\(size) MiB)")
        let tmp = FileManager.default.temporaryDirectory
        let preview = tmp.appendingPathComponent("preview.rgba")
        var fields: [String: Any] = [
            "input": input.path, "source_generation": 1,
            "film": "kodak_portra_400", "paper": "kodak_portra_endura",
            "params": defaults, "limit_preview": true, "preview_path": preview.path,
        ]
        do {
            // Open: Android's first frame is a quarter-scale render, then the
            // settled one at the screen-sized long side.
            var first: [String: Any] = [:]
            try await step("open, quick preview") {
                first = try await engine.callAny("render", fields.merging(["interactive_scale": 0.25]) { $1 })
                return "\(first["width"] ?? "?")×\(first["height"] ?? "?") on \(first["backend"] ?? "?")"
            }
            // Android scales against photo_* (what the engine renders from);
            // source_* is the photograph's whole size.
            let photoW = first["photo_width"] as? Int ?? 0
            let photoH = first["photo_height"] as? Int ?? 0
            let fullW = first["source_width"] as? Int ?? 0, fullH = first["source_height"] as? Int ?? 0
            say("Photo \(fullW)×\(fullH) (\((fullW * fullH) / 1_000_000) MP), rendered from \(photoW)×\(photoH)")
            let long = Double(max(photoW, photoH, 1)), short = Double(max(min(photoW, photoH), 1))
            let byPixels = (Double(policy.maxPreviewSourcePixels) * long / short).squareRoot().rounded(.down)
            let settled = min(long, byPixels, Double(policy.previewLongSide))
            let scale = min(settled / long, 1)
            fields["interactive_scale"] = scale < 1 ? scale : nil
            try await step("open, settled preview") {
                let r = try await engine.callAny("render", fields)
                let w = r["width"] as? Int ?? 0, h = r["height"] as? Int ?? 0
                image = try Self.image(rgba: preview, width: w, height: h)
                return "\(w)×\(h)"
            }
            let original = try await engine.callAny("original", ["input": input.path, "params": defaults, "limit_preview": true,
                                                              "preview_path": tmp.appendingPathComponent("original.rgba").path])
            say("Decoded by: \((original["input_colour"] as? [String: Any])?["summary"] as? String ?? "?")")
            // Edit: another film and a stop more exposure.
            var edited = defaults as? [String: Any] ?? [:]
            var camera = edited["camera"] as? [String: Any] ?? [:]
            camera["exposure_compensation_ev"] = 1.0
            edited["camera"] = camera
            fields["film"] = "kodak_ektar_100"
            fields["params"] = edited
            try await step("edit, settled preview") {
                let r = try await engine.callAny("render", fields)
                let w = r["width"] as? Int ?? 0, h = r["height"] as? Int ?? 0
                image = try Self.image(rgba: preview, width: w, height: h)
                return "\(w)×\(h)"
            }
            // Export: full resolution, in tiles, to a JPEG.
            let output = tmp.appendingPathComponent("export.jpg")
            try? FileManager.default.removeItem(at: output)
            try await step("export_tiled, full resolution") {
                let r = try await engine.callAny("export_tiled", [
                    "input": input.path, "film": "kodak_ektar_100", "paper": "kodak_portra_endura",
                    "params": edited, "output": output.path, "crop_after_post": true,
                    "target_tile_pixels": policy.exportTilePixels, "max_halo": policy.exportMaxHalo, "progress": true,
                ])
                let bytes = (try? output.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0
                func ms(_ key: String) -> Int { Int(r[key] as? Double ?? 0) }
                return "\(r["output_width"] ?? "?")×\(r["output_height"] ?? "?") from \(r["source_kind"] ?? "?"),"
                    + " \(r["total_tiles"] ?? "?") tiles of \(r["tile_width"] ?? "?")×\(r["tile_height"] ?? "?") on \(r["backend"] ?? "?"),"
                    + " decode \(ms("decode_ms")) ms, render \(ms("render_ms")) ms, \(bytes >> 20) MiB JPEG"
            }
            // Region-by-region Apple development must export what the whole
            // frame does. Without the memory policy the export holds the
            // whole frame, so only for photos that fit comfortably.
            if Self.compareExports, let size = Self.pixelCount(input), size <= 40_000_000 {
                try await step("check: region export = whole-frame export") {
                    var files: [URL] = []
                    for (name, bounded) in [("whole", false), ("region", true)] {
                        let out = tmp.appendingPathComponent("check-\(name).png")
                        try? FileManager.default.removeItem(at: out)
                        if bounded { policy.apply() } else { unsetenv("SPEKTRAFILM_MAX_PREVIEW_SOURCE_PIXELS") }
                        let r = try await engine.callAny("export_tiled", [
                            "input": input.path, "film": "kodak_ektar_100", "paper": "kodak_portra_endura",
                            "params": edited, "output": out.path, "crop_after_post": true,
                            "target_tile_pixels": policy.exportTilePixels, "max_halo": policy.exportMaxHalo,
                        ])
                        say("    \(name): \(r["source_kind"] ?? "?")")
                        files.append(out)
                    }
                    policy.apply()
                    return try Self.compare(files[0], files[1])
                }
            }
            await engine.releaseCaches()
            let metal = MTLCreateSystemDefaultDevice()
            say("After release_caches: \(Footprint.mib(Footprint.now().current)) MiB, Metal allocated \((metal?.currentAllocatedSize ?? 0) >> 20) MiB")
            try await Task.sleep(for: .seconds(2))
            say("  2 s later: \(Footprint.mib(Footprint.now().current)) MiB, Metal allocated \((metal?.currentAllocatedSize ?? 0) >> 20) MiB")
        } catch {
            say("Failed: \(error.localizedDescription)")
        }
    }

    private func step(_ name: String, _ work: () async throws -> String) async throws {
        say("→ \(name)")
        let sampler = PeakSampler()
        sampler.start()
        let started = Date()
        let detail = try await work()
        let peak = sampler.stop()
        let now = Footprint.now()
        say("  \(name): \(detail) in \(Int(Date().timeIntervalSince(started) * 1000)) ms; peak \(Footprint.mib(peak)) MiB, now \(Footprint.mib(now.current)) MiB, \(now.remaining >> 20) MiB left")
    }

    private static func image(rgba url: URL, width: Int, height: Int) throws -> UIImage? {
        let data = try Data(contentsOf: url)
        guard width > 0, height > 0, data.count >= width * height * 4,
              let provider = CGDataProvider(data: data as CFData),
              let cg = CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4,
                               space: CGColorSpace(name: CGColorSpace.sRGB)!,
                               bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                               provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
        else { return nil }
        return UIImage(cgImage: cg)
    }

    /// Phase 2's region-vs-whole-frame export check (slow: a whole-frame
    /// export per RAW). Results are in docs/ios-app-plan.md.
    private static let compareExports = false

    private static func pixelCount(_ url: URL) -> Int? {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
              let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let w = props[kCGImagePropertyPixelWidth] as? Int, let h = props[kCGImagePropertyPixelHeight] as? Int
        else { return nil }
        return w * h
    }

    /// "identical", or how far apart two exports' pixels are.
    private static func compare(_ a: URL, _ b: URL) throws -> String {
        if try Data(contentsOf: a) == Data(contentsOf: b) { return "identical files" }
        func pixels(_ url: URL) -> (Int, Int, [UInt16])? {
            guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
                  let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else { return nil }
            let (w, h) = (image.width, image.height)
            var data = [UInt16](repeating: 0, count: w * h * 4)
            let ok = data.withUnsafeMutableBytes { buffer -> Bool in
                guard let context = CGContext(data: buffer.baseAddress, width: w, height: h, bitsPerComponent: 16,
                                              bytesPerRow: w * 8, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                              bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
                                                  | CGBitmapInfo.byteOrder16Little.rawValue) else { return false }
                context.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
                return true
            }
            return ok ? (w, h, data) : nil
        }
        guard let (wa, ha, pa) = pixels(a), let (wb, hb, pb) = pixels(b) else { return "could not read the exports" }
        guard (wa, ha) == (wb, hb) else { return "sizes differ: \(wa)×\(ha) vs \(wb)×\(hb)" }
        var worst = 0, differing = 0
        for i in 0..<pa.count where i % 4 != 3 {
            let d = abs(Int(pa[i]) - Int(pb[i]))
            if d > 0 { differing += 1; worst = max(worst, d) }
        }
        let levels = Double(worst) / 257
        return "pixels differ: \(differing) of \(pa.count / 4 * 3) samples, worst \(String(format: "%.2f", levels)) of 255"
    }

    static func model() -> String {
        var info = utsname()
        uname(&info)
        return withUnsafeBytes(of: &info.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
    }
}

struct SpikeView: View {
    @StateObject private var spike = Spike()
    @State private var picking = false

    var body: some View {
        VStack(spacing: 12) {
            if let image = spike.image {
                Image(uiImage: image).resizable().scaledToFit()
            } else {
                ProgressView().frame(maxHeight: .infinity)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(Array(spike.lines.enumerated()), id: \.offset) { Text($0.element).font(.caption2.monospaced()) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxHeight: 260)
            .accessibilityIdentifier("spike-log")
            Button("Choose RAWs…") { picking = true }
                .disabled(spike.busy)
                .fileImporter(isPresented: $picking, allowedContentTypes: [.rawImage], allowsMultipleSelection: true) { result in
                    if case let .success(urls) = result { Task { await spike.measure(picked: urls) } }
                }
        }
        .padding()
        .background(ScreenReader { side in Task { await spike.start(screenLongSide: side) } })
    }
}

/// The window scene's screen, once the view is in a window (`UIScreen.main`
/// is deprecated as of iOS 26).
private struct ScreenReader: UIViewRepresentable {
    let found: (Int) -> Void

    func makeUIView(context: Context) -> Probe { Probe(found: found) }
    func updateUIView(_ view: Probe, context: Context) {}

    final class Probe: UIView {
        let found: (Int) -> Void
        private var reported = false
        init(found: @escaping (Int) -> Void) { self.found = found; super.init(frame: .zero) }
        required init?(coder: NSCoder) { nil }
        override func didMoveToWindow() {
            super.didMoveToWindow()
            guard !reported, let screen = window?.windowScene?.screen else { return }
            reported = true
            let bounds = screen.nativeBounds
            found(Int(max(bounds.width, bounds.height)))
        }
    }
}
