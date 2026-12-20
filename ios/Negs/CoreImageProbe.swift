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

    /// `raw` set up as `apple_raw.m`'s `configure_filter` sets it (as shot,
    /// scene-linear, no noise reduction, sharpening or local tone mapping).
    private static func sceneLinear(_ url: URL, highlightRecovery: Bool = true) -> CIRAWFilter? {
        guard let raw = CIRAWFilter(imageURL: url) else { return nil }
        raw.exposure = 0
        raw.baselineExposure = 0
        raw.shadowBias = 0
        raw.boostAmount = 0
        raw.boostShadowAmount = 0
        raw.isGamutMappingEnabled = false
        raw.extendedDynamicRangeAmount = 0
        if raw.isLocalToneMapSupported { raw.localToneMapAmount = 0 }
        if raw.isLuminanceNoiseReductionSupported { raw.luminanceNoiseReductionAmount = 0 }
        if raw.isColorNoiseReductionSupported { raw.colorNoiseReductionAmount = 0 }
        if raw.isSharpnessSupported { raw.sharpnessAmount = 0 }
        if raw.isContrastSupported { raw.contrastAmount = 0 }
        if raw.isDetailSupported { raw.detailAmount = 0 }
        if raw.isMoireReductionSupported { raw.moireReductionAmount = 0 }
        if raw.isHighlightRecoverySupported { raw.isHighlightRecoveryEnabled = highlightRecovery }
        return raw
    }

    private static func render(_ image: CIImage, _ rect: CGRect, into buffer: UnsafeMutableRawPointer,
                               width: Int, height: Int, rowBytes: Int) throws {
        let destination = CIRenderDestination(bitmapData: buffer, width: width, height: height,
                                              bytesPerRow: rowBytes, format: .RGBAf)
        destination.colorSpace = linear
        destination.alphaMode = .none
        destination.isClamped = false
        destination.isFlipped = true
        try context.startTask(toRender: image, from: rect, to: destination, at: .zero).waitUntilCompleted()
    }

    /// Is a whole-frame render repeatable, and where do tiles of it differ?
    static func compareRegions(_ url: URL, tile: Int, highlightRecovery: Bool = true) throws -> String {
        guard let raw = sceneLinear(url, highlightRecovery: highlightRecovery), let image = raw.outputImage else { return "declined" }
        let extent = image.extent.integral
        let (w, h) = (Int(extent.width), Int(extent.height))
        let rowBytes = w * 16
        let a = UnsafeMutableRawPointer.allocate(byteCount: rowBytes * h, alignment: 64)
        defer { a.deallocate() }
        let b = UnsafeMutableRawPointer.allocate(byteCount: rowBytes * h, alignment: 64)
        defer { b.deallocate() }
        func diff(_ label: String) -> String {
            let pa = a.assumingMemoryBound(to: Float.self), pb = b.assumingMemoryBound(to: Float.self)
            var count = 0, nearSeam = 0
            var worst: Float = 0
            var rows = [Int](repeating: 0, count: h)
            for y in 0..<h {
                for x in 0..<w {
                    let i = (y * w + x) * 4
                    let d = max(abs(pa[i] - pb[i]), abs(pa[i + 1] - pb[i + 1]), abs(pa[i + 2] - pb[i + 2]))
                    guard d > 1e-5 else { continue }
                    count += 1
                    rows[y] += 1
                    worst = max(worst, d)
                    let sx = min(x % tile, tile - 1 - x % tile), sy = min(y % tile, tile - 1 - y % tile)
                    if min(sx, sy) < 16 { nearSeam += 1 }
                }
            }
            let bands = stride(from: 0, to: h, by: 512).map { start in
                rows[start..<min(start + 512, h)].reduce(0, +) }
            return "\(label): \(count) of \(w * h) pixels differ, worst \(worst), \(nearSeam) within 16 px of a seam;"
                + " per 512 rows: \(bands)"
        }
        func tiles(_ size: Int, into buffer: UnsafeMutableRawPointer) throws {
            for y in stride(from: 0, to: h, by: size) {
                for x in stride(from: 0, to: w, by: size) {
                    let (tw, th) = (min(size, w - x), min(size, h - y))
                    // Core Image's origin is bottom-left; the buffer's is top-left.
                    let rect = CGRect(x: extent.minX + CGFloat(x), y: extent.maxY - CGFloat(y + th),
                                      width: CGFloat(tw), height: CGFloat(th))
                    try render(image, rect, into: buffer + y * rowBytes + x * 16, width: tw, height: th, rowBytes: rowBytes)
                }
            }
        }
        try tiles(tile, into: a)
        try tiles(1000, into: b)
        let between = diff("tiles of \(tile) vs tiles of 1000")
        try render(image, extent, into: b, width: w, height: h, rowBytes: rowBytes)
        return between + "\n" + diff("tiles of \(tile) vs whole")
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
