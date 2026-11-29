import AppKit
import ImageIO
import XCTest
@testable import NegsApp

private let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
private let data = root.appendingPathComponent("data")

private func folder() throws -> URL {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent("negs-library-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}

private func json(_ text: String) throws -> JSONValue { try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8)) }

private func write(_ text: String, sidecarOf photo: URL) throws {
    try Data(text.utf8).write(to: PhotoSidecar.url(for: photo))
}

/// Ratings and flags in the sidecar format, and the filter's rules.
final class LibraryFormatTests: XCTestCase {
    private func patch(rating: Int? = nil, flag: PhotoSidecar.Flag?? = nil, variant: String = "v1", primary: Bool = false) -> SidecarPatch {
        SidecarPatch(variant: variant, primary: primary, rating: rating, flag: flag, defaultsVersion: 1, app: "test")
    }

    func testRatingsAndFlagsChangeOnlyTheirOwnFields() throws {
        let file = try json(#"{"negs": 1, "defaultsVersion": 1, "app": "old", "future": {"x": 1}, "variants": [{"id": "v1", "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "newer": true}, "tags": ["a"]}]}"#)
        let rated = try XCTUnwrap(patch(rating: 3).applied(to: file))
        XCTAssertEqual(rated["variants"].array.first?["rating"], .number(3))
        XCTAssertEqual(rated["variants"].array.first?["edits"], file["variants"].array.first?["edits"], "edits, unknown keys included, are untouched")
        XCTAssertEqual(rated["variants"].array.first?["tags"], file["variants"].array.first?["tags"])
        XCTAssertEqual(rated["future"], file["future"])
        XCTAssertEqual(rated["app"], .string("test"))
        let flagged = try XCTUnwrap(patch(flag: .some(.reject)).applied(to: rated))
        XCTAssertEqual(flagged["variants"].array.first?["flag"], .string("reject"))
        XCTAssertEqual(flagged["variants"].array.first?["rating"], .number(3), "a 3-star reject: stars and flags are independent")
        let cleared = try XCTUnwrap(patch(rating: 0, flag: .some(nil)).applied(to: flagged))
        XCTAssertNil(cleared["variants"].array.first?.object?["rating"])
        XCTAssertNil(cleared["variants"].array.first?.object?["flag"])
        XCTAssertNotNil(cleared["variants"].array.first?.object?["edits"])
        // Read back as the library sees it.
        XCTAssertEqual(try PhotoSidecar(raw: flagged).summary, LibrarySummary(rating: 3, flag: .reject, edited: true))
    }

    func testARatingAloneMakesAFileAndClearingItRemovesIt() throws {
        XCTAssertNil(try patch(rating: 0).applied(to: nil), "nothing to hold, no file")
        XCTAssertNil(try patch(flag: .some(nil)).applied(to: nil))
        let made = try XCTUnwrap(patch(rating: 2).applied(to: nil))
        XCTAssertEqual(made["negs"], .number(1))
        XCTAssertEqual(made["defaultsVersion"], .number(1))
        XCTAssertEqual(made["variants"], .array([.object(["id": .string("v1"), "rating": .number(2)])]))
        XCTAssertNil(try patch(rating: 0).applied(to: made), "the last rating gone, the file goes")
    }

    /// An edit written after another app rated the photograph keeps the
    /// rating; a rating written over a file from another table version keeps
    /// its edits, which don't depend on it.
    func testEditsAndRatingsMergeWithTheFileAsItIsNow() throws {
        let rated = try json(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "v1", "rating": 4, "flag": "pick"}]}"#)
        let edits = SidecarPatch(variant: "v1", edits: try json(#"{"film": "kodak_gold_200", "paper": "kodak_portra_endura"}"#),
                                 known: [:], defaultsVersion: 1, app: "test")
        let both = try XCTUnwrap(edits.applied(to: rated))
        XCTAssertEqual(try PhotoSidecar(raw: both).summary, LibrarySummary(rating: 4, flag: .pick, edited: true))
        let removed = try XCTUnwrap(SidecarPatch(variant: "v1", edits: .some(nil), defaultsVersion: 1, app: "test").applied(to: both))
        XCTAssertEqual(try PhotoSidecar(raw: removed).summary, LibrarySummary(rating: 4, flag: .pick, edited: false), "edits removed, the rating stays")
    }

    func testANewPhotographsPatchesGoToTheFirstVariantAnotherAppMade() throws {
        let other = try json(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "abc", "edits": {"film": "kodak_gold_200"}}]}"#)
        let rated = try XCTUnwrap(patch(rating: 5, variant: "new00001", primary: true).applied(to: other))
        XCTAssertEqual(rated["variants"].array.count, 1)
        XCTAssertEqual(rated["variants"].array.first?["id"], .string("abc"))
        XCTAssertEqual(rated["variants"].array.first?["rating"], .number(5))
        let fresh = try XCTUnwrap(patch(rating: 1, variant: "new00001", primary: true).applied(to: nil))
        XCTAssertEqual(fresh["variants"].array.first?["id"], .string("new00001"))
    }

    func testARatingNeverWritesOverANewerFile() throws {
        let newer = try json(#"{"negs": 2, "defaultsVersion": 1, "variants": []}"#)
        XCTAssertThrowsError(try patch(rating: 3).applied(to: newer))
        let unknownTable = try json(#"{"negs": 1, "defaultsVersion": 99, "variants": []}"#)
        XCTAssertThrowsError(try patch(rating: 3).applied(to: unknownTable))
    }

    func testFilterRules() {
        let unrated = LibrarySummary(), three = LibrarySummary(rating: 3), fivePick = LibrarySummary(rating: 5, flag: .pick)
        let reject = LibrarySummary(rating: 4, flag: .reject), edited = LibrarySummary(edited: true)
        var filter = LibraryFilter()
        XCTAssertFalse(filter.active)
        XCTAssertTrue([unrated, three, fivePick, reject, edited].allSatisfy(filter.includes), "everything shows by default, rejects too")
        filter.rating = .atLeast(3)
        XCTAssertEqual([unrated, three, fivePick, reject, edited].map(filter.includes), [false, true, true, true, false])
        filter.rating = .atLeast(5)
        XCTAssertEqual([unrated, three, fivePick, reject, edited].map(filter.includes), [false, false, true, false, false])
        filter.rating = .unrated
        XCTAssertEqual([unrated, three, fivePick, reject, edited].map(filter.includes), [true, false, false, false, true])
        filter = LibraryFilter(flags: [.pick, .unflagged])
        XCTAssertEqual([unrated, three, fivePick, reject, edited].map(filter.includes), [true, true, true, false, true])
        filter = LibraryFilter(edits: .edited)
        XCTAssertEqual([unrated, three, fivePick, reject, edited].map(filter.includes), [false, false, false, false, true])
        filter = LibraryFilter(edits: .unedited)
        XCTAssertEqual([unrated, three, fivePick, reject, edited].map(filter.includes), [true, true, true, true, false])
    }

    func testTheFilterIsRememberedForTheApp() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "negs-library-tests-\(UUID().uuidString)"))
        XCTAssertEqual(LibraryFilter.load(defaults), LibraryFilter())
        let filter = LibraryFilter(rating: .atLeast(2), flags: [.reject], edits: .unedited)
        filter.save(defaults)
        XCTAssertEqual(LibraryFilter.load(defaults), filter)
        defaults.set(Data(#"{"rating":{"any":{}},"flags":["pick"],"editedOnly":true}"#.utf8), forKey: LibraryFilter.defaultsKey)
        XCTAssertEqual(LibraryFilter.load(defaults), LibraryFilter(flags: [.pick], edits: .edited), "filters saved before Unedited still read")
        LibraryFilter().save(defaults)
        XCTAssertNil(defaults.object(forKey: LibraryFilter.defaultsKey))
    }

    func testTheListingFindsSidecarsButNotTheirTemporaryFiles() throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        for name in ["b.jpg", "a10.png", "a2.png", "notes.txt", "a2.png.negs", "B.JPG.NEGS", ".a10.png.negs.tmp", "orphan.cr3.negs"] {
            try Data("x".utf8).write(to: dir.appendingPathComponent(name))
        }
        let listing = try PhotoFolder.listing(in: dir)
        XCTAssertEqual(listing.photos.map(\.name), ["a2.png", "a10.png", "b.jpg"])
        XCTAssertEqual(Set(listing.sidecars.keys), ["a2.png", "B.JPG", "orphan.cr3"])
        XCTAssertEqual(try PhotoFolder.snapshot(in: dir).map(\.name), ["a2.png", "a10.png", "b.jpg"])
    }

    /// RAW+JPEG: a RAW's camera JPEG (or HEIF) of the same name goes with
    /// it, unless it has a sidecar of its own; pairing off lists both.
    func testCameraJPEGsGoWithTheirRAWs() throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        for name in ["DSCF1.RAF", "DSCF1.JPG", "dscf2.raf", "DSCF2.jpeg", "DSCF3.JPG", "DSCF4.CR3", "DSCF4.HIF",
                     "DSCF5.NEF", "DSCF5.JPG", "DSCF5.JPG.negs", "DSCF6.png", "DSCF6.dng", "DSCF7.heic"] {
            try Data("x".utf8).write(to: dir.appendingPathComponent(name))
        }
        let paired = try PhotoFolder.listing(in: dir, pairing: true)
        XCTAssertEqual(paired.photos.map(\.name), ["DSCF1.RAF", "dscf2.raf", "DSCF3.JPG", "DSCF4.CR3", "DSCF5.JPG", "DSCF5.NEF", "DSCF6.dng", "DSCF6.png"],
                       "a JPEG without a RAW, a rated one and a PNG stay; HEIF is never a photograph")
        XCTAssertEqual(paired.companions.mapValues(\.lastPathComponent), [
            dir.appendingPathComponent("DSCF1.RAF"): "DSCF1.JPG",
            dir.appendingPathComponent("dscf2.raf"): "DSCF2.jpeg",
            dir.appendingPathComponent("DSCF4.CR3"): "DSCF4.HIF"
        ])
        let separate = try PhotoFolder.listing(in: dir, pairing: false)
        XCTAssertEqual(separate.photos.count, 10, "HEIF is not listed when not paired")
        XCTAssertTrue(separate.companions.isEmpty)
    }

    @MainActor func testRatingKeysAreIgnoredWhileTyping() {
        let window = EditorWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 200), styleMask: [.titled], backing: .buffered, defer: false)
        let field = NSTextField(frame: NSRect(x: 10, y: 10, width: 200, height: 24))
        window.contentView?.addSubview(field)
        XCTAssertTrue(MainMenu.takesRatingKeys(window))
        XCTAssertTrue(window.makeFirstResponder(field))
        XCTAssertTrue(window.firstResponder is NSText, "the field editor has the keys")
        XCTAssertFalse(MainMenu.takesRatingKeys(window))
        window.makeFirstResponder(nil)
        XCTAssertTrue(MainMenu.takesRatingKeys(window))
        XCTAssertFalse(MainMenu.takesRatingKeys(NSWindow()), "only the editing window's photograph is rated")
        XCTAssertFalse(MainMenu.takesRatingKeys(nil))
    }
}

/// The folder as the library: listing, reading sidecars, outside changes.
@MainActor final class PhotoLibraryTests: XCTestCase {
    /// After those on screen, thumbnails are developed outward from the middle
    /// of the screen, else from the open photograph, not from the folder's top.
    func testThumbnailsAreDevelopedOutwardFromTheView() {
        XCTAssertEqual(EditorModel.thumbnailCentre(onScreen: [40, 41, 42, 43, 44], open: 3), 42)
        XCTAssertEqual(EditorModel.thumbnailCentre(onScreen: [], open: 7), 7)
        XCTAssertEqual(EditorModel.thumbnailCentre(onScreen: [], open: nil), 0)
        let items = [0, 1, 2, 4, 5, 6, 9].map { (index: $0, item: "p\($0)") }
        XCTAssertEqual(EditorModel.outward(items, from: 4), ["p4", "p5", "p2", "p6", "p1", "p0", "p9"])
        XCTAssertEqual(EditorModel.outward(items, from: 3), ["p2", "p4", "p1", "p5", "p0", "p6", "p9"])
    }

    private func waitUntil(_ message: String = "", _ predicate: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(20)
        while !predicate() && Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(predicate(), message)
    }

    private func library() throws -> PhotoLibrary {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "negs-library-tests-\(UUID().uuidString)"))
        return PhotoLibrary(store: SidecarStore(), defaults: defaults)
    }

    func testRatingsArriveAfterTheListingAndFollowOutsideChanges() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let a = dir.appendingPathComponent("a.png"), b = dir.appendingPathComponent("b.png"), c = dir.appendingPathComponent("c.png")
        for photo in [a, b, c] { try Data("x".utf8).write(to: photo) }
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "1", "rating": 4, "flag": "pick"}]}"#, sidecarOf: a)
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "2", "flag": "reject", "edits": {"film": "kodak_gold_200"}}]}"#, sidecarOf: b)
        try write(#"{"negs": 9}"#, sidecarOf: c)
        let library = try library()
        var changed: [URL] = []
        library.sidecarChanged = { changed.append($0) }
        let watching = Task { await library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { library.summariesLoaded && !library.loading }
        XCTAssertEqual(library.files.map(\.name), ["a.png", "b.png", "c.png"])
        XCTAssertEqual(library.summary(for: a), LibrarySummary(rating: 4, flag: .pick))
        XCTAssertEqual(library.summary(for: b), LibrarySummary(flag: .reject, edited: true))
        XCTAssertNotNil(library.summary(for: c).problem, "a newer file is reported, not read")
        XCTAssertFalse(library.readOnly)
        XCTAssertTrue(changed.isEmpty, "the first read is no change")

        // Another app rates b and clears a.
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "2", "rating": 2, "flag": "reject", "edits": {"film": "kodak_gold_200"}}]}"#, sidecarOf: b)
        try FileManager.default.removeItem(at: PhotoSidecar.url(for: a))
        try await waitUntil("the watcher sees sidecar writes") { library.summary(for: b).rating == 2 && library.summary(for: a) == LibrarySummary() }
        XCTAssertEqual(Set(changed), [a, b])

        // Listing again on request (window became key) reads nothing unchanged.
        changed = []
        library.refreshNow()
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertTrue(changed.isEmpty)
    }

    func testAFilterHidesPhotographsButNeverTheCurrentOne() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let photos = ["a.png", "b.png", "c.png"].map { dir.appendingPathComponent($0) }
        for photo in photos { try Data("x".utf8).write(to: photo) }
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "1", "flag": "pick"}]}"#, sidecarOf: photos[1])
        let library = try library()
        library.filter = LibraryFilter(flags: [.pick])
        let watching = Task { await library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { !library.filtering }
        XCTAssertEqual(library.shown(current: nil).map(\.name), ["b.png"])
        XCTAssertEqual(library.shown(current: photos[0]).map(\.name), ["a.png", "b.png"], "the photograph under the cursor stays")
        // Rejecting the pick it's on keeps it until another is opened.
        library.set(LibrarySummary(flag: .reject), for: photos[1])
        XCTAssertEqual(library.shown(current: photos[1]).map(\.name), ["b.png"])
        XCTAssertEqual(library.shown(current: photos[2]).map(\.name), ["c.png"])
    }

    func testAReadOnlyFolderIsReported() async throws {
        let dir = try folder()
        try Data("x".utf8).write(to: dir.appendingPathComponent("a.png"))
        try FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: dir.path)
        defer {
            try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: dir.path)
            try? FileManager.default.removeItem(at: dir)
        }
        let library = try library()
        let watching = Task { await library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { library.summariesLoaded }
        XCTAssertTrue(library.readOnly)
        XCTAssertFalse(PhotoLibrary.canWrite(beside: dir.appendingPathComponent("a.png")))
    }
}

/// Rating and flagging the open photograph.
@MainActor final class LibraryModelTests: XCTestCase {
    private var paths: EnginePaths {
        EnginePaths(helper: root.appendingPathComponent("target/release/spektrafilm-native"),
                    exporter: root.appendingPathComponent("target/release/spektrafilm-f64"), data: data)
    }

    private func fixture(in dir: URL, _ name: String) throws -> URL {
        let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 96, pixelsHigh: 64, bitsPerSample: 8, samplesPerPixel: 3, hasAlpha: false,
                                      isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 96 * 3, bitsPerPixel: 24)!
        for i in 0..<(96 * 64 * 3) { bitmap.bitmapData![i] = UInt8(i % 251) }
        let url = dir.appendingPathComponent(name)
        try bitmap.representation(using: .png, properties: [:])!.write(to: url)
        return url
    }

    private func waitUntil(_ predicate: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(30)
        while !predicate() && Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(predicate())
    }

    private func model(store: SidecarStore) async throws -> EditorModel {
        guard FileManager.default.isExecutableFile(atPath: paths.helper.path) else { throw XCTSkip("Build the release helper first") }
        let defaults = UserDefaults.standard
        let cleared = ["advanceAfterRating", LibraryFilter.defaultsKey, EditorModel.newPhotoFilmKey, EditorModel.newPhotoPaperKey]
        let saved = (["autoPlaceNewImages", "sidecars"] + cleared).map { ($0, defaults.object(forKey: $0)) }
        addTeardownBlock { for (key, value) in saved { defaults.set(value, forKey: key) } }
        defaults.set(false, forKey: "autoPlaceNewImages")
        defaults.set(true, forKey: "sidecars")
        for key in cleared { defaults.removeObject(forKey: key) }
        let model = EditorModel(sidecars: store)
        addTeardownBlock { @MainActor in model.shutdown() }
        await model.start(paths: paths, restoration: Task { nil })
        return model
    }

    func testRatingsAndFlagsAreSavedBesideThePhotograph() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let photo = try fixture(in: dir, "photo.png"), other = try fixture(in: dir, "other.png")
        let store = SidecarStore()
        let model = try await model(store: store)
        model.open(photo)
        model.setRating(3)
        XCTAssertEqual(model.libraryNote?.text, "★★★")
        XCTAssertNil(model.libraryNote?.detail)
        model.setFlag(.reject)
        XCTAssertEqual(model.libraryNote?.text, "Rejected")
        model.changeRating(by: 1)
        await store.flush()
        let saved = try XCTUnwrap(try store.read(photo: photo))
        XCTAssertEqual(saved.summary, LibrarySummary(rating: 4, flag: .reject))
        XCTAssertNil(saved.variants.first?.edits, "rating isn't editing")
        // Edits join the same variant; the rating stays.
        model.set("prep.lift", .number(7))
        model.open(other)
        await store.flush()
        let both = try XCTUnwrap(try store.read(photo: photo))
        XCTAssertEqual(both.variants.count, 1)
        XCTAssertEqual(both.summary, LibrarySummary(rating: 4, flag: .reject, edited: true))
        XCTAssertFalse(FileManager.default.fileExists(atPath: PhotoSidecar.url(for: other).path))

        // Another launch reads them back when the photograph opens.
        let relaunched = try await self.model(store: store)
        relaunched.open(photo)
        XCTAssertEqual(relaunched.currentSummary, LibrarySummary(rating: 4, flag: .reject, edited: true))
        XCTAssertEqual(relaunched.value("prep.lift"), .number(7))
        relaunched.changeRating(by: 5)
        XCTAssertEqual(relaunched.currentSummary?.rating, 5, "at most five stars")
        relaunched.setRating(0); relaunched.setFlag(nil)
        XCTAssertEqual(relaunched.libraryNote?.text, "Unflagged")
        await relaunched.flushSidecars()
        XCTAssertEqual(try store.read(photo: photo)?.summary, LibrarySummary(edited: true))
        // A flag alone makes a file, and goes with it.
        relaunched.open(other)
        relaunched.setFlag(.pick)
        await relaunched.flushSidecars()
        XCTAssertEqual(try store.read(photo: other)?.summary, LibrarySummary(flag: .pick))
        relaunched.setFlag(nil)
        await relaunched.flushSidecars()
        XCTAssertFalse(FileManager.default.fileExists(atPath: PhotoSidecar.url(for: other).path), "nothing left, no file")
    }

    func testAReadOnlyFolderKeepsRatingsForTheSessionAndSaysSo() async throws {
        let dir = try folder()
        let photo = try fixture(in: dir, "photo.png"), other = try fixture(in: dir, "other.png")
        try FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: dir.path)
        defer {
            try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: dir.path)
            try? FileManager.default.removeItem(at: dir)
        }
        let store = SidecarStore()
        let model = try await model(store: store)
        model.open(photo)
        model.setRating(2)
        XCTAssertEqual(model.libraryNote?.detail, "Not saved: the folder is read-only")
        model.open(other)
        model.open(photo)
        XCTAssertEqual(model.currentSummary?.rating, 2, "kept for this session")
        await model.flushSidecars()
        XCTAssertFalse(FileManager.default.fileExists(atPath: PhotoSidecar.url(for: photo).path))
    }

    /// Another app or Mac changed the open photograph's sidecar: with no
    /// unsaved edits the newer file wins; with some, ours are written over it.
    func testOutsideChangesToTheOpenPhotograph() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let photo = try fixture(in: dir, "photo.png")
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "d1", "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 5}}}}]}"#, sidecarOf: photo)
        let store = SidecarStore()
        let model = try await model(store: store)
        let undo = UndoManager(); undo.groupsByEvent = false; model.undoManager = undo
        model.open(photo)
        XCTAssertEqual(model.value("prep.lift"), .number(5))
        // Our own edit, written: the file read back is ours, nothing reloads.
        undo.beginUndoGrouping(); model.set("prep.lift", .number(6)); undo.endUndoGrouping()
        await model.flushSidecars()
        model.sidecarChangedOnDisk(photo)
        XCTAssertEqual(model.value("prep.lift"), .number(6))
        XCTAssertTrue(undo.canUndo)

        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "d1", "rating": 1, "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 12}}}}]}"#, sidecarOf: photo)
        model.sidecarChangedOnDisk(photo)
        XCTAssertEqual(model.value("prep.lift"), .number(12), "no unsaved edits: the newer file wins")
        XCTAssertFalse(undo.canUndo, "its history is of edits that are gone")

        // Unsaved edits win, and are written over the newer file.
        undo.beginUndoGrouping(); model.set("prep.lift", .number(20)); undo.endUndoGrouping()
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "d1", "rating": 3, "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 30}}}}]}"#, sidecarOf: photo)
        model.sidecarChangedOnDisk(photo)
        XCTAssertEqual(model.value("prep.lift"), .number(20))
        await model.flushSidecars()
        let saved = try XCTUnwrap(try store.read(photo: photo)?.variants.first)
        XCTAssertEqual(saved.edits?["params.prep.lift"], .number(20))
        XCTAssertEqual(saved.rating, 3, "the newer rating stays")
    }

    func testAdvanceAfterRatingFollowsTheFilteredStrip() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png"), c = try fixture(in: dir, "c.png")
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "1", "rating": 1}]}"#, sidecarOf: b)
        let store = SidecarStore()
        let model = try await model(store: store)
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 3 }
        model.step(by: 1)
        XCTAssertEqual(model.source, b)
        model.step(by: -1)
        XCTAssertEqual(model.source, a)
        model.advanceAfterRating = true
        model.library.filter = LibraryFilter(rating: .unrated)
        model.setRating(2)
        XCTAssertEqual(model.source, c, "b is rated, so the unrated strip skips it")
        XCTAssertEqual(model.library.shown(current: c).map(\.name), ["c.png"], "a, rated now, is gone")
        model.step(by: -1)
        XCTAssertEqual(model.source, c)
        await model.flushSidecars()
        XCTAssertEqual(try store.read(photo: a)?.summary.rating, 2)
    }

    /// A flag or rating that leaves a photograph out of the filter takes it
    /// out of the strip and the grid at once, even the current one: the
    /// next one shown becomes current (in the edit view it opens), or the
    /// one before at the end. ← → step only what the filter shows.
    func testRelabellingOutOfTheFilterMovesOn() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        var photos: [URL] = []
        for name in ["a", "b", "c", "d", "e"] {
            let photo = try fixture(in: dir, name + ".png")
            if name != "c" { try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "1", "flag": "pick"}]}"#, sidecarOf: photo) }
            photos.append(photo)
        }
        let (a, b, c, d, e) = (photos[0], photos[1], photos[2], photos[3], photos[4])
        let store = SidecarStore()
        let model = try await model(store: store)
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 5 }
        model.advanceAfterRating = false
        model.library.filter = LibraryFilter(flags: [.pick])

        // The edit view: ← → pass over c, which isn't a pick.
        model.move(by: 1, extending: false)
        XCTAssertEqual(model.source, b)
        model.move(by: 1, extending: false)
        XCTAssertEqual(model.source, d, "c isn't a pick")
        model.move(by: -1, extending: false)
        XCTAssertEqual(model.source, b)
        // Unflagged, b goes and d opens.
        model.setFlag(nil)
        XCTAssertEqual(model.source, d)
        XCTAssertEqual(model.shownPhotos.map(\.url), [a, d, e])
        // At the end, the one before.
        model.move(by: 1, extending: false)
        model.setFlag(.reject)
        XCTAssertEqual(model.source, d)
        XCTAssertEqual(model.shownPhotos.map(\.url), [a, d])
        // A flag the filter still shows changes nothing.
        model.setRating(3)
        XCTAssertEqual(model.source, d)

        // The grid: the current photograph moves on.
        model.showGrid()
        model.click(a)
        model.setFlag(nil)
        XCTAssertEqual(model.selection.current, d)
        XCTAssertEqual(model.shownPhotos.map(\.url), [d])
        // Several at once.
        model.library.filter = LibraryFilter(flags: [.unflagged])
        model.click(a)
        model.click(c, shift: true)
        XCTAssertEqual(model.ratingTargets, [a, b, c])
        model.setFlag(.pick, targets: [b])
        XCTAssertEqual(model.selection.current, a, "the current one still shows")
        XCTAssertEqual(model.selection.selected, [a, c], "b left the selection with the grid")
        XCTAssertEqual(model.shownPhotos.map(\.url), [a, c])
        model.setFlag(.reject)
        XCTAssertEqual(model.shownPhotos.map(\.url), [], "none left, the grid is empty")
        XCTAssertNil(model.selection.current)
        await model.flushSidecars()
    }

    /// The last photograph a rating takes out of the filter goes too: the
    /// grid is left empty, from the edit view as well, with nothing to act
    /// on. Undo brings it back as it was, and so does another filter.
    func testRelabellingTheLastOutEmptiesTheView() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        var photos: [URL] = []
        for name in ["a", "b", "c"] {
            let photo = try fixture(in: dir, name + ".png")
            if name != "c" { try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "1", "flag": "pick"}]}"#, sidecarOf: photo) }
            photos.append(photo)
        }
        let (a, b) = (photos[0], photos[1])
        let store = SidecarStore()
        let model = try await model(store: store)
        let undo = UndoManager(); undo.groupsByEvent = false; model.undoManager = undo
        func step(_ body: () -> Void) { undo.beginUndoGrouping(); body(); undo.endUndoGrouping() }
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 3 }
        model.advanceAfterRating = false
        model.library.filter = LibraryFilter(flags: [.pick])

        // The edit view: a goes and b opens; b goes and the grid opens, empty.
        step { model.setFlag(nil) }
        XCTAssertEqual(model.source, b)
        step { model.setFlag(nil) }
        XCTAssertEqual(model.mode, .grid)
        XCTAssertNil(model.selection.current)
        XCTAssertEqual(model.shownPhotos.map(\.url), [])
        // Nothing to rate, edit, copy, paste, export or step to.
        XCTAssertEqual(model.ratingTargets, [])
        XCTAssertEqual(model.editTargets, [])
        XCTAssertNil(model.copySource)
        XCTAssertFalse(model.canExport)
        model.setRating(5)
        model.move(by: 1, extending: false)
        model.moveRow(by: 1, extending: false)
        model.selectAll()
        model.editCurrent()
        XCTAssertEqual(model.mode, .grid)
        XCTAssertNil(model.selection.current)
        XCTAssertEqual(model.library.summary(for: b).rating, 0)

        // Undo: b is a pick again, open in the edit view.
        undo.undo()
        XCTAssertEqual(model.library.summary(for: b).flag, .pick)
        XCTAssertEqual(model.mode, .photo)
        XCTAssertEqual(model.source, b)
        XCTAssertEqual(model.shownPhotos.map(\.url), [b])
        // Redo empties it again; another filter finds b.
        undo.redo()
        XCTAssertEqual(model.mode, .grid)
        XCTAssertNil(model.selection.current)
        model.library.filter = LibraryFilter(flags: [.unflagged])
        XCTAssertEqual(model.selection.current, b)
        XCTAssertEqual(model.shownPhotos.map(\.url), photos)

        // The grid: b, the last pick again, goes; undo puts it back current.
        model.library.filter = LibraryFilter(flags: [.pick])
        undo.undo()
        XCTAssertEqual(model.library.summary(for: b).flag, .pick)
        model.showGrid()
        model.click(b)
        step { model.setFlag(.reject) }
        XCTAssertNil(model.selection.current)
        XCTAssertEqual(model.shownPhotos.map(\.url), [])
        undo.undo()
        XCTAssertEqual(model.mode, .grid)
        XCTAssertEqual(model.selection.current, b)
        XCTAssertEqual(model.shownPhotos.map(\.url), [b])
        await model.flushSidecars()
    }

    /// In the grid clicks and keys move the current photograph without
    /// opening it, ratings apply to the whole selection, and leaving opens
    /// the current one. In the edit view ratings stay on the open photograph.
    /// Double-clicking the photograph fits a zoomed one, else shows the
    /// grid, as in Lightroom; never while cropping.
    func testDoubleClickingThePhotographFitsItOrShowsTheGrid() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let a = try fixture(in: dir, "a.png")
        let model = try await model(store: SidecarStore())
        model.open(a)
        try await waitUntil { model.image != nil }

        model.zoom(fit: false)
        let command = model.zoomCommand
        model.doubleClickPhotograph(zoomed: true)
        XCTAssertEqual(model.mode, .photo, "a zoomed photograph fits first")
        XCTAssertTrue(model.fitImage)
        XCTAssertNotEqual(model.zoomCommand, command)

        model.beginCrop()
        XCTAssertTrue(model.cropping)
        model.doubleClickPhotograph(zoomed: false)
        model.doubleClickPhotograph(zoomed: true)
        XCTAssertEqual(model.mode, .photo, "cropping has its own double-click")
        XCTAssertTrue(model.cropping)
        model.endCrop(apply: false)

        model.doubleClickPhotograph(zoomed: false)
        XCTAssertEqual(model.mode, .grid)
        XCTAssertEqual(model.selection.current, a)
        let shown = model.zoomCommand
        model.doubleClickPhotograph(zoomed: true)
        XCTAssertEqual(model.mode, .grid)
        XCTAssertEqual(model.zoomCommand, shown, "the grid has no photograph to zoom")
    }

    func testTheGridSelectsWithoutDevelopingAndRatesTheSelection() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png"), c = try fixture(in: dir, "c.png")
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "rating": 1}]}"#, sidecarOf: b)
        let store = SidecarStore()
        let model = try await model(store: store)
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 3 }

        model.showGrid()
        XCTAssertEqual(model.mode, .grid)
        model.click(b)
        XCTAssertEqual(model.selection.current, b)
        XCTAssertEqual(model.source, a, "nothing develops in the grid")
        model.click(c, shift: true)
        XCTAssertEqual(model.ratingTargets, [b, c])
        model.setRating(3)
        XCTAssertEqual(model.libraryNote?.text, "★★★")
        XCTAssertEqual(model.libraryNote?.count, 2)
        model.changeRating(by: 1)
        XCTAssertEqual(model.libraryNote?.text, "Rating Raised")
        await store.flush()
        XCTAssertEqual(try store.read(photo: b)?.variants.map(\.id), ["b1"], "its own variant")
        XCTAssertEqual(try store.read(photo: b)?.summary.rating, 4)
        XCTAssertEqual(try store.read(photo: c)?.summary.rating, 4, "a new file")
        XCTAssertNil(try store.read(photo: a), "the open photograph wasn't selected")

        // Rated out of the filter, they go at once; with nothing else
        // left, the grid is empty until another filter shows the open one.
        model.library.filter = LibraryFilter(rating: .atLeast(4))
        XCTAssertEqual(model.selection.selected, [b, c])
        model.setRating(0)
        XCTAssertEqual(model.shownPhotos.map(\.url), [])
        XCTAssertEqual(model.selection.selected, [])
        model.library.filter = LibraryFilter()
        XCTAssertEqual(model.selection.current, a)

        // A filter that leaves out the current photograph takes it away
        // too: the next one shown becomes current, or the nearest
        // selected one still shown.
        model.click(b)
        model.click(c, shift: true)
        model.setRating(4)
        model.click(a)
        model.library.filter = LibraryFilter(rating: .atLeast(4))
        XCTAssertEqual(model.selection.current, b)
        XCTAssertEqual(model.shownPhotos.map(\.url), [b, c])
        model.library.filter = LibraryFilter()
        model.click(a)
        model.click(c, command: true)
        model.library.filter = LibraryFilter(rating: .atLeast(4))
        XCTAssertEqual(model.selection.current, c)
        XCTAssertEqual(model.selection.selected, [c])
        model.library.filter = LibraryFilter(edits: .edited)
        XCTAssertNil(model.selection.current, "nothing passes")
        XCTAssertEqual(model.shownPhotos.map(\.url), [])
        model.library.filter = LibraryFilter()
        model.click(b)
        model.click(c, shift: true)
        model.setRating(0)
        model.click(a)

        // Arrows: two to a row here (as the sheet lays them out); up and
        // down land on the nearest across, onto a short row too.
        model.gridLayout = SheetLayout(ratios: [1.5, 1.5, 1.5], width: 2 * 1.5 * 176 + SheetLayout.gap + 2 * SheetLayout.side, target: 176)
        XCTAssertEqual(model.gridLayout?.rows.map(\.range), [0..<2, 2..<3])
        model.click(a)
        model.moveRow(by: 1, extending: false)
        XCTAssertEqual(model.selection.current, c)
        model.moveRow(by: -1, extending: false)
        XCTAssertEqual(model.selection.current, a)
        model.moveRow(by: -1, extending: false)
        XCTAssertEqual(model.selection.current, a, "nothing above the first row")
        model.move(by: 1, extending: false)
        model.moveRow(by: 1, extending: false)
        XCTAssertEqual(model.selection.current, c)
        model.moveRow(by: -1, extending: true)
        XCTAssertEqual(model.selection.selected, [a, b, c], "⇧↑ selects the range up to the photograph above")
        model.moveRow(by: 1, extending: true)
        XCTAssertEqual(model.selection.selected, [c])
        model.move(by: -1, extending: true)
        XCTAssertEqual(model.selection.selected, [b, c])
        XCTAssertEqual(model.source, a)
        model.selectAll()
        XCTAssertEqual(model.ratingTargets, [a, b, c])
        model.deselectAll()
        XCTAssertEqual(model.ratingTargets, [c])

        // Leaving opens the current photograph and keeps the selection.
        XCTAssertFalse(model.sheetFolding)
        model.click(b, command: true)
        model.editCurrent()
        XCTAssertEqual(model.mode, .photo)
        XCTAssertTrue(model.sheetFolding, "the sheet stays drawn until the window has folded it into the strip")
        model.sheetFolding = false
        XCTAssertEqual(model.source, c)
        XCTAssertEqual(model.selection.selected, [b, c])
        // In the edit view a rating is the open photograph's alone.
        model.setRating(5)
        XCTAssertEqual(model.libraryNote?.count, 1)
        XCTAssertEqual(model.library.summary(for: c).rating, 5)
        XCTAssertEqual(model.library.summary(for: b).rating, 0)
        // Opening another photograph selects it alone; ⌘ and ⇧ never open.
        model.click(a, command: true)
        XCTAssertEqual(model.source, c)
        model.click(a)
        XCTAssertEqual(model.source, a)
        XCTAssertEqual(model.selection.selected, [a])
        await model.flushSidecars()
    }

    /// Paste, Reset and Duplicate change several photographs' sidecars as
    /// one undo step each, which survives opening another photograph.
    func testPasteResetAndDuplicateAreOneUndoStepEach() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png"), c = try fixture(in: dir, "c.png")
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "rating": 2, "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 5}}}}]}"#, sidecarOf: b)
        let store = SidecarStore()
        let model = try await model(store: store)
        let strip = UserDefaults.standard.object(forKey: "filmstripVisible")
        addTeardownBlock { UserDefaults.standard.set(strip, forKey: "filmstripVisible") }
        model.filmstripVisible = true
        let undo = UndoManager(); undo.groupsByEvent = false; model.undoManager = undo
        func step(_ body: () -> Void) { undo.beginUndoGrouping(); body(); undo.endUndoGrouping() }
        func variants(_ photo: URL) throws -> [PhotoSidecar.Variant] { try store.read(photo: photo)?.variants ?? [] }
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 3 }

        step { model.set("prep.lift", .number(30)) }
        model.copyEdits()
        XCTAssertEqual(model.copiedEdits?.state.params["prep.lift"], .number(30))
        XCTAssertEqual(model.copiedEdits?.groups, EditGroup.standard)
        model.showGrid()
        model.click(b); model.click(c, shift: true)
        step { model.pasteEdits() }
        XCTAssertEqual(model.libraryNote?.count, 2)
        await model.flushSidecars()
        XCTAssertEqual(try variants(b).map(\.id), ["b1"])
        XCTAssertEqual(try variants(b).first?.rating, 2, "the rating stays")
        XCTAssertEqual(try variants(b).first?.edits?["params.prep.lift"], .number(30))
        XCTAssertEqual(try variants(b).first?.edits?["film"], .string(EditState().film), "film and paper are copied")
        XCTAssertEqual(try variants(c).first?.edits?["params.prep.lift"], .number(30))
        XCTAssertTrue(model.library.summary(for: c).edited)

        // One undo puts both back, the photograph without a file without one.
        undo.undo()
        await model.flushSidecars()
        XCTAssertEqual(try variants(b).first?.edits?["params.prep.lift"], .number(5))
        XCTAssertEqual(try variants(b).first?.edits?["film"], .string("kodak_portra_400"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: PhotoSidecar.url(for: c).path))
        XCTAssertFalse(model.library.summary(for: c).edited)
        undo.redo()
        await model.flushSidecars()
        XCTAssertEqual(try variants(c).first?.edits?["params.prep.lift"], .number(30))

        // Reset removes the edits and keeps the rating.
        step { model.resetEdits(of: [b]) }
        await model.flushSidecars()
        XCTAssertEqual(try variants(b).first?.rating, 2)
        XCTAssertNil(try variants(b).first?.edits)
        XCTAssertEqual(model.library.summary(for: b), LibrarySummary(rating: 2))

        // A duplicate is a second variant with the same edits, rating and flag, listed and selected after its photograph.
        step { model.setFlag(.pick, targets: [c]) }
        step { model.duplicate([c]) }
        await model.flushSidecars()
        let copy = try XCTUnwrap(model.selection.current)
        XCTAssertEqual(copy.photoFile, c)
        XCTAssertEqual(copy.variantID, try variants(c).last?.id)
        XCTAssertEqual(try variants(c).count, 2)
        XCTAssertEqual(try variants(c)[1].edits, try variants(c)[0].edits)
        XCTAssertEqual(try variants(c).map(\.flag), [.pick, .pick])
        XCTAssertEqual(model.library.items.map(\.name), ["a.png", "b.png", "c.png", "c.png (2)"])
        step { model.setRating(4) }
        await model.flushSidecars()
        XCTAssertEqual(try variants(c).map(\.rating), [0, 4], "only the duplicate is rated")

        // Opening it develops c with the duplicate's own edits.
        model.editCurrent()
        XCTAssertEqual(model.source, c)
        XCTAssertEqual(model.sourceItem, copy)
        XCTAssertEqual(model.value("prep.lift"), .number(30))
        step { model.set("prep.lift", .number(-10)) }
        model.open(a)
        await model.flushSidecars()
        XCTAssertEqual(try variants(c).map { $0.edits?["params.prep.lift"] }, [.number(30), .number(-10)])
        XCTAssertEqual(model.previousEdits?.params["prep.lift"], .number(-10), "the last photograph left with edits")

        // Paste from Previous onto the open photograph, then undo it, the duplicate's rating and the duplicate.
        step { model.pasteFromPrevious() }
        XCTAssertEqual(model.value("prep.lift"), .number(-10))
        undo.undo()
        XCTAssertEqual(model.value("prep.lift"), .number(30))
        XCTAssertEqual(undo.undoActionName, "Rating")
        undo.undo()
        undo.undo()
        await model.flushSidecars()
        XCTAssertEqual(try variants(c).count, 1, "the duplicate is gone")
        XCTAssertEqual(model.library.items.map(\.name), ["a.png", "b.png", "c.png"])

        // Resetting the open photograph keeps its film and removes its stored edits.
        step { model.set("film", .string("kodak_portra_400")) }
        step { model.resetEdits(of: [a]) }
        await model.flushSidecars()
        XCTAssertEqual(model.value("prep.lift"), .number(0))
        XCTAssertNil(try variants(a).first?.edits)
    }

    /// Edits copied from a photograph without any paste none: a photograph
    /// without edits stays so, and one whose edits were all in what's
    /// pasted loses them, as Reset Edits would. Its crop, never pasted by
    /// Copy Edits, stays. One undo step puts them back.
    func testPastingAnUneditedPhotographsEditsLeavesNoEdits() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png"), c = try fixture(in: dir, "c.png"), d = try fixture(in: dir, "d.png")
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "rating": 2, "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 5}}}}]}"#, sidecarOf: b)
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "d1", "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 5}}, "crop": {"angle": 2.5}}}]}"#, sidecarOf: d)
        let store = SidecarStore()
        let model = try await model(store: store)
        let strip = UserDefaults.standard.object(forKey: "filmstripVisible")
        addTeardownBlock { UserDefaults.standard.set(strip, forKey: "filmstripVisible") }
        model.filmstripVisible = true
        let undo = UndoManager(); undo.groupsByEvent = false; model.undoManager = undo
        func step(_ body: () -> Void) { undo.beginUndoGrouping(); body(); undo.endUndoGrouping() }
        func edits(_ photo: URL) throws -> JSONValue? { try store.read(photo: photo)?.variants.first?.edits }
        func exists(_ photo: URL) -> Bool { FileManager.default.fileExists(atPath: PhotoSidecar.url(for: photo).path) }
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 4 }

        // From the open photograph, unedited, onto three in the grid.
        model.copyEdits()
        model.showGrid()
        model.click(b); model.click(d, shift: true)
        step { model.pasteEdits() }
        await model.flushSidecars()
        XCTAssertFalse(exists(c), "a photograph without edits gets no .negs file")
        XCTAssertFalse(model.library.summary(for: c).edited)
        XCTAssertNil(try edits(b), "its edits were all pasted over")
        XCTAssertEqual(model.library.summary(for: b), LibrarySummary(rating: 2), "the rating stays")
        XCTAssertTrue(model.library.summary(for: d).edited, "its crop stays")
        XCTAssertEqual(try edits(d)?["crop.angle"], .number(2.5))
        XCTAssertEqual(try edits(d)?["params.prep.lift"], .null, "its lift was pasted over")
        undo.undo()
        await model.flushSidecars()
        XCTAssertEqual(try edits(b)?["params.prep.lift"], .number(5))
        XCTAssertEqual(try edits(d)?["params.prep.lift"], .number(5))
        XCTAssertFalse(exists(c))

        // From one in the grid, unedited, onto the open photograph in the edit view.
        model.click(c)
        model.copyEdits()
        model.click(b)
        model.editCurrent()
        XCTAssertEqual(model.source, b)
        XCTAssertEqual(model.value("prep.lift"), .number(5))
        step { model.pasteEdits() }
        XCTAssertEqual(model.value("prep.lift"), .number(0))
        await model.flushSidecars()
        XCTAssertNil(try edits(b))
        XCTAssertFalse(model.library.summary(for: b).edited)
        undo.undo()
        await model.flushSidecars()
        XCTAssertEqual(model.value("prep.lift"), .number(5))
        XCTAssertEqual(try edits(b)?["params.prep.lift"], .number(5))

        // Onto an open photograph without edits: nothing to save.
        model.open(c)
        step { model.pasteEdits() }
        await model.flushSidecars()
        XCTAssertFalse(exists(c))
        XCTAssertFalse(model.library.summary(for: c).edited)
    }

    /// With Match camera brightness on for new photographs, each one's own
    /// solved exposure is no edit: pasting from one without edits still
    /// leaves none. Choosing groups without the film keeps a saved film.
    func testPastingAnUneditedPhotographsEditsIgnoresItsBrightnessMatch() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png"), c = try fixture(in: dir, "c.png")
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 5}}, "brightnessMatch": {"ev": 0.7, "highlightLimited": true}}}]}"#, sidecarOf: b)
        let store = SidecarStore()
        let model = try await model(store: store)
        model.autoPlaceNewImages = true
        func edits(_ photo: URL) throws -> JSONValue? { try store.read(photo: photo)?.variants.first?.edits }
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 3 }
        XCTAssertTrue(model.matchesBrightness)
        try await waitUntil { model.error != nil || model.state.brightnessMatch?.ev != nil }
        XCTAssertNotNil(model.state.brightnessMatch?.ev, "a's own exposure is solved")

        // Lab alone: b keeps its film, so it stays edited.
        model.copyEdits(groups: [.lab])
        model.showGrid()
        model.click(b); model.click(c, shift: true)
        model.pasteEdits()
        await model.flushSidecars()
        XCTAssertEqual(try edits(b)?["film"], .string("kodak_portra_400"))
        XCTAssertEqual(try edits(b)?["params.prep.lift"], .number(5))
        XCTAssertNil(try store.read(photo: c))

        model.click(a)
        model.copyEdits()
        model.click(b); model.click(c, shift: true)
        model.pasteEdits()
        await model.flushSidecars()
        XCTAssertNil(try edits(b), "its match was on, as a new photograph's is")
        XCTAssertFalse(model.library.summary(for: b).edited)
        XCTAssertNil(try store.read(photo: c))
    }

    /// ⌘C and ⌘V reach the window controller at the end of the responder
    /// chain and copy and paste edits as ⇧⌘C and ⇧⌘V do, one undo step;
    /// a text field or view being edited takes them first.
    func testCommandCAndVCopyAndPasteEditsUnlessTextTakesThem() async throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png"), c = try fixture(in: dir, "c.png")
        let store = SidecarStore()
        let model = try await model(store: store)
        let strip = UserDefaults.standard.object(forKey: "filmstripVisible")
        addTeardownBlock { UserDefaults.standard.set(strip, forKey: "filmstripVisible") }
        model.filmstripVisible = true
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 3 }

        let controller = EditorWindowController(model: model)
        let window = try XCTUnwrap(controller.window)
        defer { window.orderOut(nil) }
        // The grid collapses the inspector; don't save that for later tests' windows.
        let split = try XCTUnwrap((window.contentViewController as? EditorFrame)?.split)
        split.splitView.autosaveName = nil
        window.setFrameAutosaveName("")
        // After the controller, which gives the model the window's.
        let undo = UndoManager(); undo.groupsByEvent = false; model.undoManager = undo
        func step(_ body: () -> Void) { undo.beginUndoGrouping(); body(); undo.endUndoGrouping() }
        func lift(_ photo: URL) throws -> JSONValue? { try store.read(photo: photo)?.variants.first?.edits?["params.prep.lift"] }
        let copy = #selector(NSText.copy(_:)), paste = #selector(NSText.paste(_:))
        /// Who the menu's Copy or Paste goes to: the first responder that has it.
        func target(_ action: Selector) -> NSResponder? {
            var responder = window.firstResponder
            while let next = responder, !next.responds(to: action) { responder = next.nextResponder }
            return responder
        }

        window.makeFirstResponder(nil)
        XCTAssertTrue(target(copy) === controller)
        XCTAssertTrue(target(paste) === controller)
        XCTAssertTrue(model.canCopyEdits)
        XCTAssertFalse(model.canPasteEdits, "nothing copied yet")

        step { model.set("prep.lift", .number(30)) }
        controller.copy(nil)
        XCTAssertEqual(model.copiedEdits?.groups, EditGroup.standard, "as Copy Edits, not Copy Edits…")
        XCTAssertEqual(model.copiedEdits?.state.params["prep.lift"], .number(30))
        model.showGrid()
        model.click(b); model.click(c, shift: true)
        XCTAssertTrue(model.canPasteEdits)
        step { controller.paste(nil) }
        XCTAssertEqual(model.libraryNote?.count, 2)
        await model.flushSidecars()
        XCTAssertEqual(try lift(b), .number(30))
        XCTAssertEqual(try lift(c), .number(30))
        undo.undo()
        await model.flushSidecars()
        XCTAssertNil(try lift(b), "one undo step takes back both")
        XCTAssertNil(try lift(c))
        XCTAssertTrue(undo.canRedo)

        // Text being edited keeps its own copy and paste.
        let canvas = split.splitViewItems[0].viewController.view
        let field = NSTextField(string: "Text")
        canvas.addSubview(field)
        XCTAssertTrue(window.makeFirstResponder(field))
        XCTAssertTrue(target(copy) is NSTextView, "the field editor")
        XCTAssertTrue(target(paste) is NSTextView)
        let text = NSTextView()
        canvas.addSubview(text)
        XCTAssertTrue(window.makeFirstResponder(text))
        XCTAssertTrue(target(copy) === text)
        XCTAssertTrue(target(paste) === text)
    }

    /// Delete moves the photograph and its sidecar to the Trash, a duplicate
    /// leaves its sidecar, and one undo step puts either back.
    func testDeleteMovesToTheTrashAndUndoPutsItBack() async throws {
        let dir = try folder(), bin = try folder()
        defer { try? FileManager.default.removeItem(at: dir); try? FileManager.default.removeItem(at: bin) }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png"), c = try fixture(in: dir, "c.png"), d = try fixture(in: dir, "d.png")
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "rating": 3}, {"id": "b2", "rating": 1}]}"#, sidecarOf: b)
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "c1", "flag": "reject"}, {"id": "c2", "rating": 2}]}"#, sidecarOf: c)
        let store = SidecarStore()
        let model = try await model(store: store)
        // Never the user's own Trash.
        model.trash = PhotoTrash(available: { _ in true }, trash: { file in
            let landed = bin.appendingPathComponent(file.lastPathComponent)
            try FileManager.default.moveItem(at: file, to: landed)
            return landed
        }, remove: { try FileManager.default.removeItem(at: $0) })
        let undo = UndoManager(); undo.groupsByEvent = false; model.undoManager = undo
        func step(_ body: () -> Void) { undo.beginUndoGrouping(); body(); undo.endUndoGrouping() }
        func exists(_ url: URL) -> Bool { FileManager.default.fileExists(atPath: url.path) }
        func variants(_ photo: URL) throws -> [PhotoSidecar.Variant] { try store.read(photo: photo)?.variants ?? [] }
        model.open(b)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.items.count == 6 }

        // In the edit view it's the open photograph alone. Its duplicate
        // stays, takes its place and opens; the file stays.
        XCTAssertEqual(model.deleteTargets, [b])
        step { model.delete(model.deletePlan(model.deleteTargets)) }
        await model.flushSidecars()
        XCTAssertEqual(model.sourceItem, b)
        XCTAssertEqual(model.library.items.map(\.name), ["a.png", "b.png", "c.png", "c.png (2)", "d.png"])
        XCTAssertTrue(exists(b))
        XCTAssertEqual(try variants(b).map(\.id), ["b2"])
        XCTAssertEqual(model.library.summary(for: b).rating, 1, "the duplicate's own rating")
        XCTAssertEqual(undo.undoActionName, "Remove Photograph")
        undo.undo()
        try await waitUntil { model.library.items.count == 6 && model.source == b }
        await model.flushSidecars()
        XCTAssertEqual(try variants(b).map(\.rating), [3, 1])
        XCTAssertEqual(model.library.summary(for: b).rating, 3)

        // With its duplicate, it goes to the Trash; the next one opens.
        let plan = model.deletePlan([b, b.variant("b2")])
        XCTAssertEqual(plan.following, 1)
        step { model.delete(plan) }
        XCTAssertEqual(model.source, c)
        XCTAssertEqual(model.library.items.map(\.name), ["a.png", "c.png", "c.png (2)", "d.png"], "gone at once")
        try await waitUntil { !exists(b) && exists(bin.appendingPathComponent("b.png")) && exists(bin.appendingPathComponent("b.png.negs")) }
        XCTAssertEqual(undo.undoActionName, "Move to Trash")

        undo.undo()
        try await waitUntil { exists(b) && model.source == b && model.library.items.count == 6 }
        XCTAssertEqual(try variants(b).map(\.rating), [3, 1], "its sidecar is back with it")
        XCTAssertFalse(exists(bin.appendingPathComponent("b.png")))
        undo.redo()
        try await waitUntil { !exists(b) && model.library.items.count == 4 }
        undo.undo()
        try await waitUntil { exists(b) && model.library.items.count == 6 }

        // A duplicate alone leaves its sidecar; the photograph stays.
        model.showGrid()
        model.click(c.variant("c2"))
        step { model.requestDelete(asking: false) }
        await model.flushSidecars()
        XCTAssertEqual(try variants(c).map(\.id), ["c1"])
        XCTAssertTrue(exists(c))
        XCTAssertEqual(model.selection.current, d, "the next photograph is current")
        XCTAssertEqual(undo.undoActionName, "Remove Duplicate")
        undo.undo()
        try await waitUntil { model.selection.selected == [c.variant("c2")] }
        await model.flushSidecars()
        XCTAssertEqual(try variants(c).map(\.id), ["c1", "c2"])

        // Delete Rejected Photographs: c, and its duplicate takes its place.
        XCTAssertEqual(model.rejected, [c])
        step { model.delete(model.deletePlan(model.rejected)) }
        await model.flushSidecars()
        XCTAssertTrue(exists(c))
        XCTAssertEqual(try variants(c).map(\.id), ["c2"])
        XCTAssertEqual(model.library.items.map(\.name), ["a.png", "b.png", "b.png (2)", "c.png", "d.png"])

        // With everything gone there's no photograph; undo opens one again.
        model.selectAll()
        step { model.delete(model.deletePlan(model.deleteTargets)) }
        XCTAssertNil(model.source)
        XCTAssertEqual(model.mode, .photo)
        try await waitUntil { [a, b, d].allSatisfy { !exists($0) } }
        undo.undo()
        try await waitUntil { [a, b, d].allSatisfy(exists) && model.source != nil }
        await model.flushSidecars()
    }

    /// Edited photographs get thumbnails developed with their edits: the
    /// open one from its preview on leaving it, the others in a background
    /// helper, which also solves a pasted match and stores it.
    func testEditedThumbnailsOnLeavingAndInTheBackground() async throws {
        let dir = try folder(), thumbnails = try folder()
        defer { try? FileManager.default.removeItem(at: dir); try? FileManager.default.removeItem(at: thumbnails) }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png"), c = try fixture(in: dir, "c.png")
        // b as a paste leaves it: the match on, not solved for these edits.
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 5}}, "brightnessMatch": {"highlightLimited": false}}}]}"#, sidecarOf: b)
        let store = SidecarStore()
        let model = try await model(store: store)
        let edited = EditedThumbnailStore(directory: thumbnails)
        model.editedThumbnails = edited
        func file(_ url: URL) -> PhotoFile? { model.library.items.first { $0.url == url } }
        func made(_ url: URL) -> Bool {
            guard let file = file(url), let look = model.library.looks[url], let key = edited.key(for: file, look: look) else { return false }
            return edited.contains(key)
        }
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 3 && model.previewCurrent }
        XCTAssertNil(model.library.looks[a], "unedited: the embedded preview")
        XCTAssertNotNil(model.library.looks[b])

        // b in the background, its match solved and stored first.
        try await waitUntil { made(b) }
        let match = try store.read(photo: b)?.variants.first?.edits?["brightnessMatch"]
        XCTAssertEqual(match?["ev"].double.isFinite, true, "solved: \(String(describing: match))")
        XCTAssertEqual(match?["solved"], .null, "stored as solved")
        XCTAssertEqual(try store.read(photo: b)?.variants.first?.edits?["params.prep.lift"], .number(5), "the edits stay")
        let key = try XCTUnwrap(file(b).flatMap { edited.key(for: $0, look: model.library.looks[b]!) })
        let image = try XCTUnwrap(edited.image(key, maxPixels: 1024))
        XCTAssertEqual(max(image.width, image.height), 512)
        XCTAssertNotNil(model.editedThumbnail(for: b))

        // a from its preview, once edited and left.
        model.set("prep.lift", .number(20))
        try await waitUntil { model.previewCurrent }
        model.open(c)
        try await waitUntil { made(a) }
        XCTAssertGreaterThan(model.thumbnailVersions[a] ?? 0, 0)
        await model.flushSidecars()
    }

    /// Edits pasted onto a photograph while its background thumbnail solves
    /// its match: the solved match isn't stored over them, and the thumbnail
    /// of the edits it was developed with isn't filed under the new ones.
    /// 0.20.3 filed it under the new edits' look and never redeveloped them,
    /// so the grid kept a colour thumbnail of a photograph pasted onto Tri-X.
    func testEditsChangedWhileABackgroundMatchIsSolvedGetTheirOwnThumbnail() async throws {
        let dir = try folder(), thumbnails = try folder()
        defer { try? FileManager.default.removeItem(at: dir); try? FileManager.default.removeItem(at: thumbnails) }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png")
        // b as a paste leaves it: the match on, not solved for these edits.
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 5}}, "brightnessMatch": {"highlightLimited": false}}}]}"#, sidecarOf: b)
        let store = SidecarStore()
        let model = try await model(store: store)
        let edited = EditedThumbnailStore(directory: thumbnails)
        model.editedThumbnails = edited
        var saved: [(item: URL, look: String, film: String)] = []
        model.thumbnailSaved = { item, look, edits, _ in saved.append((item, look, edits.film)) }
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 2 && model.previewCurrent }
        let colourLook = try XCTUnwrap(model.library.looks[b])

        // a on Tri-X, copied; pasted onto b just as b's match is solved.
        model.chooseFilm("kodak_trix")
        XCTAssertEqual(model.film, "kodak_trix")
        model.copyEdits(from: a)
        var pasted = false
        model.thumbnailMatchSolved = { item in
            guard item == b, !pasted else { return }
            pasted = true
            model.pasteEdits(onto: [b])
        }
        try await waitUntil { pasted }
        XCTAssertEqual(try store.read(photo: b)?.variants.first?.edits?["film"], .string("kodak_trix"), "the paste stays")

        // b's thumbnail for the pasted edits, developed with them.
        func made(_ url: URL) -> Bool {
            guard let file = model.library.items.first(where: { $0.url == url }), let look = model.library.looks[url],
                  let key = edited.key(for: file, look: look) else { return false }
            return edited.contains(key)
        }
        try await waitUntil { model.library.looks[b] != colourLook && made(b) && saved.contains { $0.item == b && $0.look == model.library.looks[b] } }
        XCTAssertEqual(try store.read(photo: b)?.variants.first?.edits?["film"], .string("kodak_trix"))
        let wrong = saved.filter { $0.item == b && $0.look != colourLook && $0.film != "kodak_trix" }
        XCTAssertEqual(wrong.map(\.film), [], "a thumbnail of b's earlier edits filed under the pasted ones")
        XCTAssertTrue(saved.contains { $0.item == b && $0.look == model.library.looks[b] && $0.film == "kodak_trix" })
        await model.flushSidecars()
    }

    /// Photographs without edits get thumbnails developed as they'd open:
    /// the default film and paper, their match solved for the thumbnail
    /// only, nothing written beside them. A new default film redevelops
    /// them and leaves edited ones alone. With sidecars off every photograph
    /// develops as new.
    func testUneditedPhotographsAreDevelopedWithTheDefaults() async throws {
        let dir = try folder(), thumbnails = try folder()
        defer { try? FileManager.default.removeItem(at: dir); try? FileManager.default.removeItem(at: thumbnails) }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png"), c = try fixture(in: dir, "c.png")
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 5}}}}]}"#, sidecarOf: b)
        let store = SidecarStore()
        let model = try await model(store: store)
        model.autoPlaceNewImages = true
        let edited = EditedThumbnailStore(directory: thumbnails)
        model.editedThumbnails = edited
        model.renderArchive = EditedThumbnailStore(directory: thumbnails.appendingPathComponent("renders", isDirectory: true), limit: 1 << 30)
        func made(_ url: URL) -> Bool {
            guard let file = model.library.items.first(where: { $0.url == url }), let look = model.thumbnailLook(for: url),
                  let key = edited.key(for: file, look: look) else { return false }
            return edited.contains(key)
        }
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 3 && model.previewCurrent && !model.brightnessMatchPending }
        let unedited = try XCTUnwrap(model.uneditedLook)
        XCTAssertNil(model.library.looks[c])
        XCTAssertEqual(model.thumbnailLook(for: c), unedited)
        XCTAssertEqual(model.thumbnailLook(for: b), model.library.looks[b])
        XCTAssertNotEqual(model.thumbnailLook(for: b), unedited)
        // The open, unedited photograph shows what a new one opens with.
        XCTAssertEqual(EditorModel.uneditedLook(of: model.state), unedited)

        try await waitUntil { made(b) && made(c) }
        XCTAssertNotNil(model.editedThumbnail(for: c))
        XCTAssertFalse(FileManager.default.fileExists(atPath: PhotoSidecar.url(for: c).path), "nothing written beside an unedited photograph")
        let bVersion = model.thumbnailVersions[b]

        // Opening c, its developed thumbnail stands in for the camera's
        // preview until the develop arrives, which replaces it.
        let standIn = try XCTUnwrap(model.developedThumbnail(of: c)?())
        XCTAssertEqual(max(standIn.width, standIn.height), Int(EditedThumbnailStore.longSide))
        XCTAssertNil(model.keptRender(of: c)?(), "never opened, nothing kept")
        model.open(c)
        try await waitUntil { model.previewCurrent && !model.brightnessMatchPending }
        XCTAssertNil(model.standIn)
        XCTAssertNotNil(model.image)
        let cSize = model.imageSize
        model.open(a)
        try await waitUntil { model.previewCurrent && !model.brightnessMatchPending }
        // Left, c's develop is kept, and laid out at its size when it's next opened.
        try await waitUntil { model.keptRender(of: c)?() != nil }
        let kept = try XCTUnwrap(model.keptRender(of: c)?())
        XCTAssertEqual(kept.1, cSize)
        XCTAssertLessThanOrEqual(max(kept.0.width, kept.0.height), EditedThumbnailStore.renderLongSide)
        try await waitUntil { made(b) && made(c) }

        // A new default film: c again, b as it was.
        let film = try XCTUnwrap(model.films.first { $0.id != model.newPhotoFilm && !$0.positive }?.id)
        model.setNewPhotoFilm(film)
        XCTAssertNotEqual(model.uneditedLook, unedited)
        XCTAssertEqual(model.film, film, "a, open and unedited, follows")
        try await waitUntil { made(c) }
        XCTAssertEqual(model.thumbnailVersions[b], bVersion)
        XCTAssertTrue(made(b))

        // Sidecars off: b develops as new too.
        model.sidecarsEnabled = false
        XCTAssertEqual(model.thumbnailLook(for: b), model.uneditedLook)
        try await waitUntil { made(b) }
        model.sidecarsEnabled = true

        // Emptied: the folder's developed again.
        try await waitUntil { made(b) }
        await model.emptyThumbnailCache()
        XCTAssertFalse(made(b) || made(c))
        try await waitUntil { made(b) && made(c) }
        await model.flushSidecars()
    }

    /// In Low Power Mode only the thumbnails on screen are developed; the
    /// rest of the folder follows once it's off.
    func testLowPowerModeDevelopsOnlyThoseOnScreen() async throws {
        let dir = try folder(), thumbnails = try folder()
        defer { try? FileManager.default.removeItem(at: dir); try? FileManager.default.removeItem(at: thumbnails) }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png"), c = try fixture(in: dir, "c.png")
        let model = try await model(store: SidecarStore())
        model.lowPowerMode = true
        let edited = EditedThumbnailStore(directory: thumbnails)
        model.editedThumbnails = edited
        model.renderArchive = EditedThumbnailStore(directory: thumbnails.appendingPathComponent("renders", isDirectory: true), limit: 1 << 30)
        func made(_ url: URL) -> Bool {
            guard let file = model.library.items.first(where: { $0.url == url }), let look = model.thumbnailLook(for: url),
                  let key = edited.key(for: file, look: look) else { return false }
            return edited.contains(key)
        }
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 3 && model.previewCurrent && !model.brightnessMatchPending }
        let fileB = try XCTUnwrap(model.library.items.first { $0.url == b })
        model.thumbnailShown(fileB, true)
        try await waitUntil { made(b) }
        try await Task.sleep(for: .seconds(1.5))
        XCTAssertFalse(made(c), "off screen, not developed in Low Power Mode")

        model.lowPowerMode = false
        try await waitUntil { made(c) }
        await model.flushSidecars()
    }

    /// The match an unedited photograph's thumbnail solves on the reduced
    /// decode is the one the editor solves on the whole photograph, to within
    /// what a re-solve ignores. Needs a camera RAW.
    func testAMatchSolvedOnTheReducedDecodeIsTheWholeOnes() async throws {
        guard let path = ProcessInfo.processInfo.environment["SPEKTRAFILM_RAW_TEST_FILE"] else {
            throw XCTSkip("Set SPEKTRAFILM_RAW_TEST_FILE to a camera RAW")
        }
        let raw = URL(fileURLWithPath: path)
        let model = try await model(store: SidecarStore())
        model.autoPlaceNewImages = true
        model.open(raw)
        try await waitUntil { model.error != nil || model.previewCurrent && !model.brightnessMatchPending && !model.matchingBrightness }
        XCTAssertNil(model.error)
        let whole = try XCTUnwrap(model.state.brightnessMatch?.ev)
        let engine = try EngineClient(paths: paths, quality: .utility)
        defer { engine.stop() }
        let buffer = engine.directory.appendingPathComponent("reduced.rgba"), reference = engine.directory.appendingPathComponent("reduced.png")
        let request = model.matchSolveState(model.state)
        let (_, decoded) = try await engine.request([
            "command": .string("thumbnail"), "input": .string(raw.path), "source_generation": .number(1),
            "film": .string(request.film), "paper": .string(request.paper), "params": request.params,
            "long_side": .number(Double(EditedThumbnailStore.longSide)), "preview_path": .string(buffer.path), "reduced_decode": .bool(true),
        ])
        XCTAssertEqual(decoded["reduced_decode"], .bool(true))
        let size = CGSize(width: decoded["source_width"].double, height: decoded["source_height"].double)
        let reduced = try await EditorModel.solveBrightnessMatch(engine: engine, source: raw, generation: 1, size: size, raw: true,
                                                                 request: request, reference: reference).exposure
        print("match on the whole decode \(whole) EV, on the reduced one \(reduced) EV")
        XCTAssertEqual(reduced, whole, accuracy: 0.05)
    }

    func testBatchExportsEachPhotographWithItsOwnEdits() async throws {
        let dir = try folder(), out = try folder(), alone = try folder()
        defer { for url in [dir, out, alone] { try? FileManager.default.removeItem(at: url) } }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png"), c = try fixture(in: dir, "c.png")
        // b edited and rated, its match on but not solved for these edits; c never edited.
        try write(#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "rating": 4, "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 5}}, "brightnessMatch": {"highlightLimited": false}}}]}"#, sidecarOf: b)
        let store = SidecarStore()
        let model = try await model(store: store)
        let journal = FileManager.default.temporaryDirectory.appendingPathComponent("negs-batch-\(UUID().uuidString)/active-export.json")
        defer { try? FileManager.default.removeItem(at: journal.deletingLastPathComponent()) }
        model.batchJournalURL = journal
        model.autoPlaceNewImages = true
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 3 && model.previewCurrent && !model.brightnessMatchPending }
        // a: another film than the default, and 3 stars.
        let film = try XCTUnwrap(model.films.first { $0.id != model.state.film && !$0.positive }?.id)
        model.chooseFilm(film)
        try await waitUntil { model.previewCurrent && !model.brightnessMatchPending && !model.matchingBrightness }
        model.setRating(3)

        model.showGrid()
        model.selectAll()
        XCTAssertEqual(model.exportTitle, "Export 3 Photographs…")
        XCTAssertTrue(model.canExport)
        var options = BatchOptions()
        options.format = OutputFormat.png.rawValue
        let started = await model.exportBatch(model.exportTargets, to: out, options: options)
        let run = try XCTUnwrap(started)
        let newFilm = model.newPhotoFilm
        XCTAssertNotEqual(newFilm, film)
        XCTAssertEqual(run.items.map(\.fileName), ["a_\(film).png", "b_kodak_portra_400.png", "c_\(newFilm).png"], "c has the default film, not the open photograph's")
        XCTAssertEqual(run.items.map(\.needsMatch), [false, true, true])
        XCTAssertTrue(model.batchRunning)
        XCTAssertFalse(model.canExport, "one batch at a time")
        try await waitUntil { FileManager.default.fileExists(atPath: journal.path) }
        await run.task?.value
        XCTAssertEqual(run.items.map(\.status), [.done, .done, .done], "\(run.items.map { $0.reason ?? "" })")
        XCTAssertFalse(FileManager.default.fileExists(atPath: journal.path), "the journal goes when the batch ends")
        XCTAssertNil(model.batch, "a batch without failures is forgotten")

        let files = ["a_\(film).png", "b_kodak_portra_400.png", "c_\(newFilm).png"].map { out.appendingPathComponent($0) }
        XCTAssertEqual(files.map(ExportRating.read), [3, 4, nil])
        // b's match solved and stored with its edits; c gets no sidecar.
        let match = try store.read(photo: b)?.variants.first?.edits?["brightnessMatch"]
        XCTAssertEqual(match?["ev"].double.isFinite, true, "solved: \(String(describing: match))")
        XCTAssertEqual(try store.read(photo: b)?.variants.first?.edits?["params.prep.lift"], .number(5))
        XCTAssertFalse(FileManager.default.fileExists(atPath: PhotoSidecar.url(for: c).path))
        // Each exported alone, as today, gives the same bytes: a open as it
        // was, and c opened after it, with the default film and its match solved.
        // (Not c against a: a kept an exposure solved before its film
        // changed, as a change under 0.05 EV does.)
        for (photo, file) in [(a, files[0]), (c, files[2])] {
            model.open(photo)
            try await waitUntil { model.previewCurrent && !model.brightnessMatchPending && !model.matchingBrightness }
            XCTAssertEqual(model.state.film, photo == a ? film : newFilm)
            let single = alone.appendingPathComponent(file.lastPathComponent)
            await model.export(to: single, engine: .reference, size: options.size, save: options.save)
            XCTAssertEqual(try Data(contentsOf: single), try Data(contentsOf: file), file.lastPathComponent)
        }

        // Again into the same folder: Add a Number, then Skip.
        model.showGrid()
        model.selectAll()
        let numbered = await model.exportBatch([b], to: out, options: options)
        let again = try XCTUnwrap(numbered)
        await again.task?.value
        XCTAssertEqual(again.items.first?.written?.lastPathComponent, "b_kodak_portra_400 2.png")
        options.existing = .skip
        let skipping = await model.exportBatch([b], to: out, options: options)
        let skipped = try XCTUnwrap(skipping)
        await skipped.task?.value
        XCTAssertEqual(skipped.items.first?.status, .skipped)
        await model.flushSidecars()
    }

    /// Open in Lightroom's batch: 16-bit TIFFs in the export settings'
    /// colour space with the rating, named `a-Negs.tif`; never opened here.
    func testOpenInLightroomDevelopsSixteenBitTIFFsWithTheirRatings() async throws {
        let dir = try folder(), out = try folder()
        defer { for url in [dir, out] { try? FileManager.default.removeItem(at: url) } }
        let a = try fixture(in: dir, "a.png"), b = try fixture(in: dir, "b.png")
        let defaults = UserDefaults.standard
        let savedSpace = defaults.object(forKey: "colorSpace"), savedEngine = defaults.object(forKey: "exportEngine")
        defer { defaults.set(savedSpace, forKey: "colorSpace"); defaults.set(savedEngine, forKey: "exportEngine") }
        SaveSettings.chosenSpace = 1  // Display P3
        ExportEngine.selected = .reference  // Fast needs the CLI beside the app
        let model = try await model(store: SidecarStore())
        model.batchJournalURL = out.appendingPathComponent("journal/active-export.json")
        model.open(a)
        let watching = Task { await model.library.watch(dir) }
        defer { watching.cancel() }
        try await waitUntil { model.library.summariesLoaded && model.library.files.count == 2 && model.previewCurrent }
        model.setRating(2)
        model.showGrid()
        model.selectAll()

        model.lightroomApps = LightroomApps()
        XCTAssertEqual(model.lightroomKinds, [], "hidden without Lightroom")
        XCTAssertFalse(model.canOpenInLightroom(.cloud, targets: model.exportTargets))
        model.lightroomApps = LightroomApps(cloud: URL(fileURLWithPath: "/Applications/Adobe Lightroom.app"))
        XCTAssertEqual(model.lightroomKinds, [.cloud])
        model.lightroomApps = LightroomApps(cloud: URL(fileURLWithPath: "/Applications/Adobe Lightroom.app"),
                                            classic: URL(fileURLWithPath: "/Applications/Adobe Lightroom Classic/Adobe Lightroom Classic.app"))
        XCTAssertEqual(model.lightroomKinds, [.cloud, .classic], "both installed: two items")
        model.lightroomApps = LightroomApps(classic: URL(fileURLWithPath: "/Applications/Adobe Lightroom Classic/Adobe Lightroom Classic.app"))
        XCTAssertEqual(model.lightroomKinds, [.classic])
        model.lightroomApps = LightroomApps(cloud: URL(fileURLWithPath: "/Applications/Adobe Lightroom.app"))
        XCTAssertTrue(model.canOpenInLightroom(.cloud, targets: model.exportTargets))
        XCTAssertTrue(model.canExport([b]))

        let options = model.lightroomOptions(.cloud)
        XCTAssertEqual(options.outputFormat, .tiff)
        XCTAssertEqual(options.bitDepth, 16)
        XCTAssertEqual(options.size, ExportSize.full)
        // Finishing hands nothing to a Lightroom that has since gone.
        model.lightroomApps = LightroomApps()
        let started = await model.exportBatch(model.exportTargets, to: out, options: options)
        let run = try XCTUnwrap(started)
        XCTAssertEqual(StatusText.exporting(run.finished, of: run.total, to: run.journal.options.lightroom), "Sending 1 of 2 photographs to Lightroom")
        XCTAssertTrue(model.lightroomSending, "no cleanup while its TIFFs are written: a photograph sent again has Lightroom's copy's name and size")
        await run.task?.value
        XCTAssertFalse(model.lightroomSending)
        XCTAssertEqual(run.items.map(\.status), [.done, .done], "\(run.items.map { $0.reason ?? "" })")
        XCTAssertEqual(model.status, "Lightroom isn’t installed any more")
        let files = ["a-Negs.tif", "b-Negs.tif"].map { out.appendingPathComponent($0) }
        XCTAssertEqual(files.map(ExportRating.read), [2, nil])
        for file in files {
            let source = try XCTUnwrap(CGImageSourceCreateWithURL(file as CFURL, nil))
            let properties = try XCTUnwrap(CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any])
            XCTAssertEqual(properties[kCGImagePropertyDepth] as? Int, 16, file.lastPathComponent)
            XCTAssertEqual(properties[kCGImagePropertyProfileName] as? String, "Display P3", file.lastPathComponent)
            XCTAssertEqual(properties[kCGImagePropertyPixelWidth] as? Int, 96, "full size")
        }
        await model.flushSidecars()
    }

    func testThePopoversRuleIsYellowOnlyForWhatExported() throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        func item(_ name: String, _ status: BatchItem.Status) -> BatchItem {
            var item = BatchItem(item: dir.appendingPathComponent(name), title: name, state: EditState(), needsMatch: false, storesMatch: false,
                                 rating: nil, fileName: name, size: nil, look: nil)
            item.status = status
            return item
        }
        func run(_ statuses: [BatchItem.Status]) throws -> BatchRun {
            let items = statuses.enumerated().map { item("IMG_\($0.offset).CR3", $0.element) }
            return BatchRun(journal: BatchJournal(destination: dir, bookmark: try dir.bookmarkData(), options: BatchOptions(), items: items),
                            journalURL: dir.appendingPathComponent("active-export.json"))
        }
        let mixed = try run([.done, .failed, .skipped, .waiting])
        XCTAssertEqual(mixed.ruleParts.exported, 0.25, accuracy: 1e-9)
        XCTAssertEqual(mixed.ruleParts.other, 0.5, accuracy: 1e-9)
        // Every photograph failed: finished, but no yellow.
        let failed = try run([.failed, .failed])
        XCTAssertEqual(failed.fraction, 1)
        XCTAssertEqual(failed.ruleParts.exported, 0)
        XCTAssertEqual(failed.ruleParts.other, 1, accuracy: 1e-9)
        XCTAssertEqual(try run([]).ruleParts.exported, 0)
    }

    func testBatchJournalRoundTrip() throws {
        let dir = try folder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let url = dir.appendingPathComponent("j/active-export.json")
        var state = EditState(params: .object(["prep": .object(["lift": .number(5)])]))
        state.brightnessMatch = BrightnessMatch()
        let photo = dir.appendingPathComponent("IMG.CR3")
        let journal = BatchJournal(destination: dir, bookmark: try dir.bookmarkData(), options: BatchOptions(),
                                   items: [BatchItem(item: photo.variant("v2"), title: "IMG.CR3 (2)", state: state, needsMatch: true, storesMatch: true,
                                                     rating: -1, fileName: "IMG (2)_kodak_gold_200.jpeg", size: CGSize(width: 6000, height: 4000), look: "abc")])
        try journal.write(to: url)
        XCTAssertEqual(BatchJournal.read(from: url), journal)
        XCTAssertEqual(journal.remaining, 1)
        XCTAssertEqual(EditorModel.batchName(photo.variant("v2"), title: "IMG.CR3 (2)"), "IMG (2)")
        BatchJournal.remove(at: url)
        XCTAssertNil(BatchJournal.read(from: url))
    }

}
