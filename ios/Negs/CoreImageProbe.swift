import CoreImage
import Foundation

/// Phase 2 experiment, outside the engine: can Core Image develop a RAW in
/// the export's tiles, and at preview size, within the memory rules? Renders
/// what `apple_raw.m` renders (linear extended sRGB, RGBA float), but one
/// region at a time into a reused buffer, as a native `ExportSource` would.
enum CoreImageProbe {
    private static let linear = CGColorSpace(name: CGColorSpace.extendedLinearSRGB)!
    private static let context = CIContext(options: [
        .workingColorSpace: linear,
        .workingFormat: CIFormat.RGBAf,
        .cacheIntermediates: false,
    ])

    /// Develops `url` in tiles of `tile`×`tile`; returns a summary.
    static func tiles(_ url: URL, tile: Int) throws -> String {
        guard let raw = CIRAWFilter(imageURL: url), let image = raw.outputImage else {
            return "Core Image declined the file"
        }
        let extent = image.extent.integral
        let (w, h) = (Int(extent.width), Int(extent.height))
        let rowBytes = tile * 16
        let buffer = UnsafeMutableRawPointer.allocate(byteCount: rowBytes * tile, alignment: 64)
        defer { buffer.deallocate() }
        var count = 0
        var first = 0.0
        let started = Date()
        for y in stride(from: 0, to: h, by: tile) {
            for x in stride(from: 0, to: w, by: tile) {
                let (tw, th) = (min(tile, w - x), min(tile, h - y))
                let destination = CIRenderDestination(bitmapData: buffer, width: tw, height: th,
                                                      bytesPerRow: rowBytes, format: .RGBAf)
                destination.colorSpace = linear
                destination.alphaMode = .none
                destination.isClamped = false
                let rect = CGRect(x: extent.minX + CGFloat(x), y: extent.minY + CGFloat(y),
                                  width: CGFloat(tw), height: CGFloat(th))
                try context.startTask(toRender: image, from: rect, to: destination, at: .zero)
                    .waitUntilCompleted()
                count += 1
                if count == 1 { first = Date().timeIntervalSince(started) }
            }
        }
        let total = Date().timeIntervalSince(started)
        return "\(w)×\(h) with \(raw.decoderVersion), \(count) tiles of \(tile)², first tile \(Int(first * 1000)) ms, all \(Int(total * 1000)) ms"
    }

    /// Develops `url` reduced to `longSide` with `scaleFactor`, as a preview.
    static func preview(_ url: URL, longSide: Int) throws -> String {
        guard let raw = CIRAWFilter(imageURL: url), let full = raw.outputImage else {
            return "Core Image declined the file"
        }
        raw.scaleFactor = Float(Double(longSide) / max(full.extent.width, full.extent.height))
        guard let image = raw.outputImage else { return "no reduced image" }
        let extent = image.extent.integral
        let (w, h) = (Int(extent.width), Int(extent.height))
        let buffer = UnsafeMutableRawPointer.allocate(byteCount: w * h * 16, alignment: 64)
        defer { buffer.deallocate() }
        let destination = CIRenderDestination(bitmapData: buffer, width: w, height: h,
                                              bytesPerRow: w * 16, format: .RGBAf)
        destination.colorSpace = linear
        destination.alphaMode = .none
        destination.isClamped = false
        try context.startTask(toRender: image, from: extent, to: destination, at: .zero).waitUntilCompleted()
        return "\(w)×\(h) at scale \(String(format: "%.3f", raw.scaleFactor))"
    }
}
