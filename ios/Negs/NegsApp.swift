import SwiftUI
import UIKit
import os
import CoreImage

@main
struct NegsApp: App {
    var body: some Scene {
        WindowGroup { SpikeView() }
    }
}

/// Phase 0 of docs/ios-app-plan.md: the bundled sample through the engine,
/// with the numbers the plan records.
@MainActor
final class Spike: ObservableObject {
    @Published var image: UIImage?
    @Published var lines: [String] = ["Starting the engine…"] {
        // Also to stdout, so `devicectl … --console` shows a device run.
        didSet { for line in lines where !oldValue.contains(line) { print("NEGS-SPIKE \(line)") } }
    }

    private let launched = Date()
    private var engine: Engine?

    func run() async {
        do {
            let resources = Bundle.main.resourceURL!
            let engine = try Engine(dataDirectory: resources.appendingPathComponent("data"))
            self.engine = engine
            var started = Date()
            let catalog = try await engine.call("catalog")
            let profiles = (catalog["profiles"] as? [[String: Any]])?.count ?? 0
            lines = ["Device: \(Self.model()), \(ProcessInfo.processInfo.physicalMemory >> 20) MiB RAM, \(os_proc_available_memory() >> 20) MiB available to the app",
                     "Catalog: \(profiles) profiles in \(ms(started))"]

            let preview = FileManager.default.temporaryDirectory.appendingPathComponent("preview.rgba")
            started = Date()
            let result = try await engine.call("render", [
                "input": resources.appendingPathComponent("DSC_2498.dng").path,
                "film": "kodak_portra_400",
                "paper": "kodak_portra_endura",
                "params": catalog["defaults"] ?? [:],
                "limit_preview": true,
                "max_source_pixels": 4_400_000,
                "preview_path": preview.path,
            ])
            let width = result["width"] as? Int ?? 0, height = result["height"] as? Int ?? 0
            image = try Self.image(rgba: preview, width: width, height: height)
            lines.append("Render: \(width)×\(height) on \(result["backend"] as? String ?? "?") in \(ms(started))")
            lines.append("First frame \(ms(launched)) after launch")
            lines.append("Memory: \(Self.footprintMiB()) MiB now")
            started = Date()
            _ = try await engine.call("render", [
                "input": resources.appendingPathComponent("DSC_2498.dng").path,
                "film": "kodak_ektar_100",
                "paper": "kodak_portra_endura",
                "params": catalog["defaults"] ?? [:],
                "limit_preview": true,
                "max_source_pixels": 4_400_000,
                "preview_path": preview.path,
            ])
            image = try Self.image(rgba: preview, width: width, height: height)
            lines.append("Second film (Ektar 100): \(ms(started)); memory \(Self.footprintMiB()) MiB")
            started = Date()
            let original = try await engine.call("original", [
                "input": resources.appendingPathComponent("DSC_2498.dng").path,
                "params": catalog["defaults"] ?? [:],
                "limit_preview": true,
                "max_source_pixels": 4_400_000,
                "preview_path": FileManager.default.temporaryDirectory.appendingPathComponent("original.rgba").path,
            ])
            let colour = original["input_colour"] as? [String: Any]
            lines.append("Original: \(colour?["summary"] as? String ?? "?") in \(ms(started))")
            lines.append(Self.coreImageRAW(resources.appendingPathComponent("DSC_2498.dng")))
            // Without max_source_pixels, as desktop asks: RAWs go through
            // Auto (Apple RAW, then rawler) instead of the bounded rawler path.
            engine.releaseCaches()
            started = Date()
            let uncapped = try await engine.call("render", [
                "input": resources.appendingPathComponent("DSC_2498.dng").path,
                "film": "kodak_portra_400",
                "paper": "kodak_portra_endura",
                "params": catalog["defaults"] ?? [:],
                "limit_preview": true,
                "preview_path": preview.path,
            ])
            image = try Self.image(rgba: preview, width: uncapped["width"] as? Int ?? 0, height: uncapped["height"] as? Int ?? 0)
            let decodedBy = try await engine.call("original", [
                "input": resources.appendingPathComponent("DSC_2498.dng").path,
                "params": catalog["defaults"] ?? [:],
                "limit_preview": true,
                "preview_path": FileManager.default.temporaryDirectory.appendingPathComponent("original.rgba").path,
            ])["input_colour"] as? [String: Any]
            lines.append("Uncapped render: \(ms(started)), \(decodedBy?["summary"] as? String ?? "?"); memory \(Self.footprintMiB()) MiB")
            lines.append("Done")
        } catch {
            lines.append("Failed: \(error.localizedDescription)")
        }
    }

    private func ms(_ since: Date) -> String { "\(Int(Date().timeIntervalSince(since) * 1000)) ms" }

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

    /// What Core Image itself says about the file, apart from the engine.
    static func coreImageRAW(_ url: URL) -> String {
        guard let filter = CIRAWFilter(imageURL: url) else { return "Core Image: CIRAWFilter(imageURL:) returned nil" }
        let versions = filter.supportedDecoderVersions.map(\.rawValue).joined(separator: ", ")
        let size = filter.nativeSize
        let output = filter.outputImage
        return "Core Image: decoders [\(versions)], native \(Int(size.width))×\(Int(size.height)), output \(output == nil ? "nil" : "ok")"
    }

    static func model() -> String {
        var info = utsname()
        uname(&info)
        return withUnsafeBytes(of: &info.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
    }

    /// What iOS counts against the app's memory limit.
    static func footprintMiB() -> Int {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let status = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        return status == KERN_SUCCESS ? Int(info.phys_footprint >> 20) : -1
    }
}

struct SpikeView: View {
    @StateObject private var spike = Spike()

    var body: some View {
        VStack(spacing: 12) {
            if let image = spike.image {
                Image(uiImage: image).resizable().scaledToFit()
            } else {
                ProgressView().frame(maxHeight: .infinity)
            }
            VStack(alignment: .leading, spacing: 4) {
                ForEach(spike.lines, id: \.self) { Text($0).font(.footnote.monospaced()) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("spike-log")
        }
        .padding()
        .task { await spike.run() }
    }
}
