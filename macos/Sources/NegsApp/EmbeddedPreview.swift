import CoreGraphics
import Foundation
import ImageIO

/// A RAW file's embedded JPEG previews found from its header and read with
/// `pread`, never by handing ImageIO the RAW: ImageIO maps a RAW whole to
/// find its preview, and mapping a file that iCloud Drive, Dropbox or any
/// other File Provider hasn't downloaded downloads all of it (~40 MB for a
/// 0.5 MB preview). Reads fetch only the ranges they touch.
///
/// The same rules as `crates/negs-app/src/embedded_preview.rs`, so the Mac
/// and the PC show the same preview. TIFF-based RAWs (CR2, NEF, ARW, DNG,
/// ORF, RW2, PEF and the like): the JPEGs named by `JPEGInterchangeFormat`,
/// by a single strip with JPEG compression, or by RW2's `JpgFromRaw`, in
/// IFD0, the IFDs chained after it and their SubIFDs. Fuji RAF: the JPEG its
/// header points at. Anything else (CR3, a lossless-JPEG raw strip, a tiled
/// preview) finds nothing, and the caller goes through ImageIO as before.
enum EmbeddedPreview {
    /// One embedded JPEG: where it is and its size as stored.
    struct JPEG: Equatable, Sendable {
        var offset: UInt64
        var length: UInt64
        var width: Int
        var height: Int

        var longSide: Int { max(width, height) }
        var ratio: Double { Double(width) / Double(max(height, 1)) }
    }

    /// What the header says: the previews, and the EXIF orientation (1 to
    /// 8) if the file's own IFDs give one.
    struct Previews: Equatable, Sendable {
        var jpegs: [JPEG]
        var orientation: Int?

        /// Previews further than this from the largest one's shape are left
        /// out: a camera's small thumbnail is often 4:3 with black bands
        /// round a 3:2 picture.
        static let shapeTolerance = 0.015

        /// The largest preview, the photograph's shape as its camera shows it.
        var largest: JPEG? {
            jpegs.max { ($0.width * $0.height, $0.length) < ($1.width * $1.height, $1.length) }
        }

        /// The smallest preview at least `pixels` on its long side and of
        /// the largest one's shape, else the largest.
        func forSize(_ pixels: Int) -> JPEG? {
            guard let largest else { return nil }
            return jpegs
                .filter { abs(($0.ratio - largest.ratio) / largest.ratio) <= Self.shapeTolerance && $0.longSide >= pixels }
                .min { ($0.longSide, $0.length) < ($1.longSide, $1.length) } ?? largest
        }

        /// Width ÷ height as shown upright: the largest preview's, turned by
        /// the orientation.
        var ratio: Double? {
            guard let j = largest else { return nil }
            return (orientation ?? 1) >= 5 ? Double(j.height) / Double(max(j.width, 1)) : j.ratio
        }
    }

    // MARK: Reading a file

    /// `url`'s previews; nil if it has none this can find, or can't be read.
    static func find(_ url: URL) -> Previews? {
        guard let file = FileBytes(url), let previews = find(in: file), !previews.jpegs.isEmpty else { return nil }
        return previews
    }

    /// The smallest preview at least `maxPixels` on its long side, decoded
    /// scaled to fit `maxPixels` and turned upright; nil if the header gives
    /// none (the caller falls back to ImageIO on the RAW).
    static func thumbnail(_ url: URL, maxPixels: Int) -> CGImage? {
        guard let file = FileBytes(url), let previews = find(in: file), let jpeg = previews.forSize(maxPixels),
              let length = Int(exactly: jpeg.length), let bytes = file.read(jpeg.offset, length) else { return nil }
        return decode(Data(bytes), maxPixels: maxPixels, orientation: previews.orientation)
    }

    /// A JPEG's bytes decoded to fit `maxPixels`, upright by `orientation`
    /// if the RAW gives one, else by the JPEG's own. A JPEG cut short
    /// decodes grey at the bottom without an error, so it is refused.
    static func decode(_ data: Data, maxPixels: Int, orientation: Int?) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
              CGImageSourceGetStatus(source) == .statusComplete else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: orientation == nil,
            kCGImageSourceThumbnailMaxPixelSize: maxPixels,
            kCGImageSourceShouldCacheImmediately: true
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        guard let orientation, orientation != 1 else { return image }
        return oriented(image, orientation)
    }

    /// `image` turned as EXIF `orientation` (2 to 8) says to show it.
    static func oriented(_ image: CGImage, _ orientation: Int) -> CGImage? {
        let (w, h) = (CGFloat(image.width), CGFloat(image.height))
        let turned = orientation >= 5
        let space = image.colorSpace.flatMap { $0.model == .rgb ? $0 : nil } ?? CGColorSpace(name: CGColorSpace.sRGB)!
        guard let context = CGContext(data: nil, width: turned ? image.height : image.width, height: turned ? image.width : image.height,
                                      bitsPerComponent: 8, bytesPerRow: 0, space: space,
                                      bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return nil }
        // Core Graphics' y runs up: a negative angle turns the picture clockwise.
        switch orientation {
        case 2: context.translateBy(x: w, y: 0); context.scaleBy(x: -1, y: 1)
        case 3: context.translateBy(x: w, y: h); context.rotate(by: .pi)
        case 4: context.translateBy(x: 0, y: h); context.scaleBy(x: 1, y: -1)
        case 5: // Transpose: a quarter clockwise, then mirrored left to right.
            context.translateBy(x: h, y: 0); context.scaleBy(x: -1, y: 1)
            context.translateBy(x: 0, y: w); context.rotate(by: -.pi / 2)
        case 6: context.translateBy(x: 0, y: w); context.rotate(by: -.pi / 2)
        case 7: // Transverse: a quarter clockwise, then mirrored top to bottom.
            context.translateBy(x: 0, y: w); context.scaleBy(x: 1, y: -1)
            context.translateBy(x: 0, y: w); context.rotate(by: -.pi / 2)
        case 8: context.translateBy(x: h, y: 0); context.rotate(by: .pi / 2)
        default: return image
        }
        context.interpolationQuality = .none
        context.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
        return context.makeImage()
    }

    // MARK: Bytes

    /// Somewhere to read bytes from: a file, or an array in the tests.
    protocol Bytes {
        var size: UInt64 { get }
        /// Exactly `length` bytes at `offset`, or nil.
        func read(_ offset: UInt64, _ length: Int) -> [UInt8]?
    }

    /// A file read with `pread`, small reads in 16 KB blocks kept for the
    /// walk (a header's dozens of little reads are a few blocks, and a File
    /// Provider fetches 16 KB at least anyway).
    final class FileBytes: Bytes {
        static let block = 16_384
        let size: UInt64
        private let fd: Int32
        private var blocks: [UInt64: [UInt8]] = [:]

        init?(_ url: URL) {
            fd = open(url.path, O_RDONLY | O_CLOEXEC)
            guard fd >= 0 else { return nil }
            var info = stat()
            guard fstat(fd, &info) == 0, info.st_size > 0 else { close(fd); return nil }
            size = UInt64(info.st_size)
        }

        deinit { close(fd) }

        func read(_ offset: UInt64, _ length: Int) -> [UInt8]? {
            guard length >= 0, offset <= size, UInt64(length) <= size - offset else { return nil }
            if length > 2 * Self.block { return direct(offset, length) }
            var out: [UInt8] = []
            out.reserveCapacity(length)
            let blockSize = UInt64(Self.block)
            var p = offset
            let end = offset + UInt64(length)
            while p < end {
                let index = p / blockSize
                guard let block = block(index) else { return nil }
                let start = Int(p - index * blockSize)
                let take = min(block.count - start, Int(end - p))
                guard take > 0 else { return nil }
                out.append(contentsOf: block[start..<start + take])
                p += UInt64(take)
            }
            return out
        }

        private func block(_ index: UInt64) -> [UInt8]? {
            if let block = blocks[index] { return block }
            let start = index * UInt64(Self.block)
            guard let block = direct(start, Int(min(UInt64(Self.block), size - start))) else { return nil }
            blocks[index] = block
            return block
        }

        private func direct(_ offset: UInt64, _ length: Int) -> [UInt8]? {
            var buffer = [UInt8](repeating: 0, count: length)
            var done = 0
            while done < length {
                let n = buffer.withUnsafeMutableBytes { pread(fd, $0.baseAddress! + done, length - done, off_t(offset) + off_t(done)) }
                if n < 0, errno == EINTR { continue }
                guard n > 0 else { return nil }
                done += n
            }
            return buffer
        }
    }

    struct ArrayBytes: Bytes {
        let bytes: [UInt8]
        var size: UInt64 { UInt64(bytes.count) }
        func read(_ offset: UInt64, _ length: Int) -> [UInt8]? {
            guard length >= 0, offset <= size, UInt64(length) <= size - offset else { return nil }
            return Array(bytes[Int(offset)..<Int(offset) + length])
        }
    }

    // MARK: Header

    static func find(in at: Bytes) -> Previews? {
        guard let head = at.read(0, Int(min(16, at.size))) else { return nil }
        if head.count >= 16, head.prefix(15).elementsEqual("FUJIFILMCCD-RAW".utf8) { return raf(at) }
        guard head.count >= 8 else { return nil }
        let e: Endian
        switch (head[0], head[1]) {
        case (0x49, 0x49): e = Endian(little: true)
        case (0x4d, 0x4d): e = Endian(little: false)
        default: return nil
        }
        // TIFF's 42, Olympus' "RO"/"RS" and Panasonic's 0x55.
        guard [42, 0x4f52, 0x5352, 0x55].contains(e.u16(head, 2)) else { return nil }
        var walk = Walk(e: e)
        walk.chain(at, UInt64(e.u32(head, 4)), depth: 0)
        var jpegs: [JPEG] = []
        for (offset, length) in walk.jpegs {
            if let jpeg = jpeg(at, offset, length), !jpegs.contains(where: { $0.offset == jpeg.offset }) { jpegs.append(jpeg) }
        }
        return Previews(jpegs: jpegs, orientation: walk.orientation)
    }

    /// RAF: the header's JPEG offset and length at 84 and 88, big-endian.
    private static func raf(_ at: Bytes) -> Previews? {
        guard let field = at.read(84, 8) else { return nil }
        let e = Endian(little: false)
        let found = jpeg(at, UInt64(e.u32(field, 0)), UInt64(e.u32(field, 4)))
        return Previews(jpegs: found.map { [$0] } ?? [], orientation: nil)
    }

    struct Endian {
        let little: Bool
        func u16(_ b: [UInt8], _ at: Int) -> UInt16 {
            little ? UInt16(b[at]) | UInt16(b[at + 1]) << 8 : UInt16(b[at]) << 8 | UInt16(b[at + 1])
        }
        func u32(_ b: [UInt8], _ at: Int) -> UInt32 {
            let (x, y) = (UInt32(u16(b, at)), UInt32(u16(b, at + 2)))
            return little ? x | y << 16 : x << 16 | y
        }
    }

    static let maxIFDs = 32, maxEntries = 1000

    struct Walk {
        let e: Endian
        var jpegs: [(UInt64, UInt64)] = []
        var orientation: Int?
        var visited: [UInt64] = []

        /// An IFD and those chained after it.
        mutating func chain(_ at: Bytes, _ start: UInt64, depth: Int) {
            var offset = start, ifd0 = depth == 0
            while offset != 0, visited.count < maxIFDs, !visited.contains(offset) {
                visited.append(offset)
                guard let next = ifd(at, offset, depth: depth, ifd0: ifd0) else { return }
                ifd0 = false
                offset = next
            }
        }

        /// Reads one IFD's previews; the next IFD's offset.
        mutating func ifd(_ at: Bytes, _ offset: UInt64, depth: Int, ifd0: Bool) -> UInt64? {
            let e = e
            guard let head = at.read(offset, 2) else { return nil }
            let count = Int(e.u16(head, 0))
            guard count > 0, count <= maxEntries, let table = at.read(offset + 2, count * 12 + 4) else { return nil }
            var interchange: UInt64?, interchangeLength: UInt64?
            var strip: UInt64?, stripLength: UInt64?, compression: UInt64?
            var subs: [UInt64] = []
            var exif: UInt64?
            for entry in 0..<count {
                let b = entry * 12
                let (tag, kind, n) = (e.u16(table, b), e.u16(table, b + 2), e.u32(table, b + 4))
                let value = b + 8
                // The first value of a SHORT or LONG.
                let first: () -> UInt64? = {
                    switch kind {
                    case 3: UInt64(e.u16(table, value))
                    case 4, 13: UInt64(e.u32(table, value))
                    default: nil
                    }
                }
                switch tag {
                case 0x0103: compression = first()
                case 0x0111 where n == 1: strip = first()
                case 0x0117 where n == 1: stripLength = first()
                case 0x0201: interchange = first()
                case 0x0202: interchangeLength = first()
                // RW2's JpgFromRaw: the JPEG's bytes as the value.
                case 0x002e where kind == 7 && n > 4: jpegs.append((UInt64(e.u32(table, value)), UInt64(n)))
                case 0x0112 where ifd0 || orientation == nil:
                    if let o = first(), (1...8).contains(o) { orientation = Int(o) }
                case 0x014a where depth < 3:
                    if n == 1 {
                        if let sub = first() { subs.append(sub) }
                    } else if kind == 4 || kind == 13 {
                        let k = min(Int(n), maxIFDs)
                        if let list = at.read(UInt64(e.u32(table, value)), k * 4) {
                            subs += (0..<k).map { UInt64(e.u32(list, $0 * 4)) }
                        }
                    }
                case 0x8769 where depth < 3: exif = first()
                default: break
                }
            }
            if let interchange, let interchangeLength { jpegs.append((interchange, interchangeLength)) }
            // A single strip of old- or new-style JPEG (a lossless raw is
            // weeded out by its SOF3).
            if let strip, let stripLength, compression == 6 || compression == 7 { jpegs.append((strip, stripLength)) }
            for sub in subs { chain(at, sub, depth: depth + 1) }
            // Only its orientation, when IFD0 has none.
            if let exif, !visited.contains(exif), visited.count < maxIFDs {
                visited.append(exif)
                _ = ifd(at, exif, depth: depth + 1, ifd0: false)
            }
            return UInt64(e.u32(table, count * 12))
        }
    }

    /// A baseline or progressive JPEG at `offset`: its stored size from its
    /// frame header. A lossless or arithmetic one (a raw strip), or anything
    /// else, gives nil.
    static func jpeg(_ at: Bytes, _ offset: UInt64, _ length: UInt64) -> JPEG? {
        guard length >= 64, offset <= at.size, length <= at.size - offset, at.read(offset, 2) == [0xff, 0xd8] else { return nil }
        var p = offset + 2
        let end = offset + length
        for _ in 0..<64 {
            guard p + 4 <= end, let marker = at.read(p, 4), marker[0] == 0xff else { return nil }
            let kind = marker[1]
            if kind == 0xff { p += 1; continue }
            let segment = UInt64(marker[2]) << 8 | UInt64(marker[3])
            switch kind {
            case 0xc0...0xc2:
                guard let sof = at.read(p + 4, 5) else { return nil }
                let height = Int(sof[1]) << 8 | Int(sof[2]), width = Int(sof[3]) << 8 | Int(sof[4])
                return width > 0 && height > 0 ? JPEG(offset: offset, length: length, width: width, height: height) : nil
            // Lossless, hierarchical or arithmetic: not a picture to show.
            case 0xc3, 0xc5...0xc7, 0xc9...0xcb, 0xcd...0xcf, 0xd8, 0xd9, 0xda: return nil
            default: p += 2 + segment
            }
        }
        return nil
    }
}
