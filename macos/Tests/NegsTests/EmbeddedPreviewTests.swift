import ImageIO
import UniformTypeIdentifiers
import XCTest
@testable import NegsApp

/// A RAW's embedded previews found from its header and read with `pread`
/// (`EmbeddedPreview`), the rules of `crates/negs-app/src/embedded_preview.rs`.
final class EmbeddedPreviewTests: XCTestCase {
    /// A little-endian TIFF: IFD0 with an orientation and a JPEG by
    /// JPEGInterchangeFormat, one SubIFD with a bigger JPEG strip, and a
    /// lossless-JPEG raw strip in another.
    private func tiff() -> [UInt8] {
        func jpeg(_ sof: UInt8, _ w: UInt16, _ h: UInt16) -> [UInt8] {
            var j: [UInt8] = [0xff, 0xd8, 0xff, 0xe1, 0x00, 0x04, 0, 0, 0xff, sof, 0x00, 0x11, 8]
            j += [UInt8(h >> 8), UInt8(h & 0xff), UInt8(w >> 8), UInt8(w & 0xff)]
            return j + [UInt8](repeating: 0, count: 200 - j.count)
        }
        func le16(_ v: UInt16) -> [UInt8] { [UInt8(v & 0xff), UInt8(v >> 8)] }
        func le32(_ v: UInt32) -> [UInt8] { (0..<4).map { UInt8((v >> (8 * $0)) & 0xff) } }
        func entry(_ tag: UInt16, _ kind: UInt16, _ n: UInt32, _ value: UInt32) -> [UInt8] { le16(tag) + le16(kind) + le32(n) + le32(value) }
        let ifd0: UInt32 = 8
        let subList = ifd0 + 2 + 4 * 12 + 4
        let subA = subList + 8
        let subB = subA + 2 + 3 * 12 + 4
        let data = subB + 2 + 3 * 12 + 4
        let (smallAt, bigAt, rawAt) = (data, data + 200, data + 600)
        var f: [UInt8] = Array("II*\0".utf8) + le32(8)
        f += le16(4) + entry(0x0112, 3, 1, 6) + entry(0x014a, 4, 2, subList) + entry(0x0201, 4, 1, smallAt) + entry(0x0202, 4, 1, 200) + le32(0)
        f += le32(subA) + le32(subB)
        f += le16(3) + entry(0x0103, 3, 1, 6) + entry(0x0111, 4, 1, bigAt) + entry(0x0117, 4, 1, 200) + le32(0)
        f += le16(3) + entry(0x0103, 3, 1, 7) + entry(0x0111, 4, 1, rawAt) + entry(0x0117, 4, 1, 200) + le32(0)
        XCTAssertEqual(UInt32(f.count), data, "layout")
        // The 1620 one isn't named by any IFD.
        return f + jpeg(0xc0, 640, 480) + jpeg(0xc0, 6000, 4000) + jpeg(0xc2, 1620, 1080) + jpeg(0xc3, 6000, 4000)
    }

    func testFindsTheBaselineAndProgressivePreviewsAndNotTheLosslessRaw() throws {
        let previews = try XCTUnwrap(EmbeddedPreview.find(in: EmbeddedPreview.ArrayBytes(bytes: tiff())))
        XCTAssertEqual(previews.jpegs.map { [$0.width, $0.height] }, [[640, 480], [6000, 4000]])
        XCTAssertEqual(previews.orientation, 6)
        XCTAssertEqual(previews.largest?.width, 6000)
        // Turned a quarter: 4000 wide, 6000 high.
        XCTAssertEqual(try XCTUnwrap(previews.ratio), 4000.0 / 6000.0, accuracy: 1e-9)
    }

    func testTheSmallestBigEnoughOfTheLargestOnesShape() {
        let j = { (w: Int, h: Int) in EmbeddedPreview.JPEG(offset: UInt64(w), length: 1000, width: w, height: h) }
        let previews = EmbeddedPreview.Previews(jpegs: [j(160, 120), j(1620, 1080), j(6000, 4000), j(570, 380)], orientation: nil)
        XCTAssertEqual(previews.forSize(432)?.width, 570)
        XCTAssertEqual(previews.forSize(768)?.width, 1620)
        XCTAssertEqual(previews.forSize(8000)?.width, 6000)
        // The 4:3 one is never chosen, however small the size.
        XCTAssertEqual(previews.forSize(100)?.width, 570)
    }

    func testNothingFromWhatIsntTiffOrRaf() {
        XCTAssertNil(EmbeddedPreview.find(in: EmbeddedPreview.ArrayBytes(bytes: Array("\0\0\0\u{18}ftypcrx \0\0\0\u{1}".utf8))))
        XCTAssertNil(EmbeddedPreview.find(in: EmbeddedPreview.ArrayBytes(bytes: Array("short".utf8))))
    }

    /// A RAF: the header's offset and length at 84 and 88 point at a JPEG.
    func testRafFromItsHeader() throws {
        let jpeg = try jpegData(width: 48, height: 32, orientation: 1)
        var f = Array("FUJIFILMCCD-RAW 0201FF383501".utf8)
        f += [UInt8](repeating: 0, count: 84 - f.count)
        let offset = UInt32(148), length = UInt32(jpeg.count)
        f += (0..<4).map { UInt8((offset >> (24 - 8 * $0)) & 0xff) } + (0..<4).map { UInt8((length >> (24 - 8 * $0)) & 0xff) }
        f += [UInt8](repeating: 0, count: Int(offset) - f.count) + jpeg + [UInt8](repeating: 0, count: 1000)
        let previews = try XCTUnwrap(EmbeddedPreview.find(in: EmbeddedPreview.ArrayBytes(bytes: f)))
        XCTAssertEqual(previews.jpegs, [EmbeddedPreview.JPEG(offset: 148, length: UInt64(jpeg.count), width: 48, height: 32)])
        XCTAssertNil(previews.orientation)
    }

    /// A JPEG cut short is refused, not shown grey at the bottom.
    func testAShortJpegIsRefused() throws {
        let jpeg = try jpegData(width: 64, height: 48, orientation: 1)
        XCTAssertNotNil(EmbeddedPreview.decode(Data(jpeg), maxPixels: 64, orientation: nil))
        XCTAssertNil(EmbeddedPreview.decode(Data(jpeg.prefix(jpeg.count / 2)), maxPixels: 64, orientation: nil))
    }

    /// Every orientation the RAW gives turns the picture as ImageIO turns a
    /// JPEG that carries it.
    func testOrientationsMatchImageIO() throws {
        for orientation in 1...8 {
            let jpeg = try jpegData(width: 24, height: 16, orientation: orientation, pattern: true)
            let source = try XCTUnwrap(CGImageSourceCreateWithData(Data(jpeg) as CFData, nil))
            let expected = try XCTUnwrap(CGImageSourceCreateThumbnailAtIndex(source, 0, [
                kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: 24
            ] as CFDictionary))
            // Given by the RAW: the JPEG's own orientation is ignored.
            let ours = try XCTUnwrap(EmbeddedPreview.decode(Data(jpeg), maxPixels: 24, orientation: orientation))
            XCTAssertEqual([ours.width, ours.height], [expected.width, expected.height], "orientation \(orientation)")
            XCTAssertLessThan(difference(ours, expected), 2, "orientation \(orientation)")
            // Not given: the JPEG's own.
            let own = try XCTUnwrap(EmbeddedPreview.decode(Data(jpeg), maxPixels: 24, orientation: nil))
            XCTAssertLessThan(difference(own, expected), 2, "own orientation \(orientation)")
        }
    }

    /// `NEGS_PREVIEW_FOLDER=<folder>`: each RAW's preview from its header
    /// against ImageIO's from the RAW.
    func testAFoldersRawsMatchImageIO() throws {
        guard let folder = ProcessInfo.processInfo.environment["NEGS_PREVIEW_FOLDER"] else { throw XCTSkip("NEGS_PREVIEW_FOLDER not set") }
        let urls = try FileManager.default.contentsOfDirectory(at: URL(fileURLWithPath: folder), includingPropertiesForKeys: nil)
            .filter { EditorModel.rawExtensions.contains($0.pathExtension.lowercased()) }.sorted { $0.path < $1.path }
        for url in urls {
            let started = Date()
            let ours = EmbeddedPreview.thumbnail(url, maxPixels: 432)
            let ms = Date().timeIntervalSince(started) * 1000
            let source = try XCTUnwrap(CGImageSourceCreateWithURL(url as CFURL, nil))
            let theirs = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceThumbnailMaxPixelSize: 432
            ] as CFDictionary)
            let line = String(format: "%7.2f ms %@ ours %@ ImageIO %@", ms, url.lastPathComponent,
                              ours.map { "\($0.width)x\($0.height)" } ?? "none", theirs.map { "\($0.width)x\($0.height)" } ?? "none")
            print(line)
            if let ours, let theirs, ours.width == theirs.width, ours.height == theirs.height {
                XCTAssertLessThan(difference(ours, theirs), 6, url.lastPathComponent)
            }
        }
    }

    // MARK: Helpers

    /// A JPEG with EXIF `orientation`; with `pattern`, a different colour in
    /// each corner so a wrong turn shows.
    private func jpegData(width: Int, height: Int, orientation: Int, pattern: Bool = false) throws -> [UInt8] {
        let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                              space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        context.setFillColor(CGColor(red: 0.5, green: 0.5, blue: 0.5, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        if pattern {
            let (w, h) = (CGFloat(width) / 2, CGFloat(height) / 2)
            for (i, colour) in [(1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0), (1.0, 1.0, 1.0)].enumerated() {
                context.setFillColor(CGColor(red: colour.0, green: colour.1, blue: colour.2, alpha: 1))
                context.fill(CGRect(x: CGFloat(i % 2) * w, y: CGFloat(i / 2) * h, width: w, height: h))
            }
        }
        let data = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(data, UTType.jpeg.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, try XCTUnwrap(context.makeImage()),
                                   [kCGImagePropertyOrientation: orientation, kCGImageDestinationLossyCompressionQuality: 1.0] as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return [UInt8](data as Data)
    }

    /// The mean absolute difference per channel, 0 to 255.
    private func difference(_ a: CGImage, _ b: CGImage) -> Double {
        func pixels(_ image: CGImage) -> [UInt8] {
            var buffer = [UInt8](repeating: 0, count: image.width * image.height * 4)
            let context = CGContext(data: &buffer, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
                                    space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
            context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
            return buffer
        }
        let (x, y) = (pixels(a), pixels(b))
        guard x.count == y.count else { return .infinity }
        var sum = 0
        for i in x.indices where i % 4 != 3 { sum += abs(Int(x[i]) - Int(y[i])) }
        return Double(sum) / Double(x.count / 4 * 3)
    }
}
