import SwiftUI
import PhotosUI
import UniformTypeIdentifiers

/// A photo picked from Photos, as its original file (a RAW stays a RAW).
struct PickedFile: Transferable {
    let url: URL
    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .image) { received in
            let dir = Storage.cache("picked").appendingPathComponent(UUID().uuidString)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let target = dir.appendingPathComponent(received.file.lastPathComponent)
            try FileManager.default.copyItem(at: received.file, to: target)
            return PickedFile(url: target)
        }
    }
}

/// The editor's screen (Android EditorScreen.kt): the photograph above, the
/// inspector's tabs below in a panel with three heights.
struct EditorView: View {
    @State private var editor = Editor()
    @State private var textures = BorderTextures()
    @State private var tab = "Stock"
    @State private var panel = Panel.medium
    @State private var dragHeight: CGFloat?
    @State private var pickerItem: PhotosPickerItem?
    @State private var showPhotos = false
    @State private var showFiles = false
    @State private var showExport = false
    @State private var exported: (url: URL, to: ExportDestination)?
    @State private var zoom: CGFloat = 1
    @State private var zoomBase: CGFloat = 1
    @State private var pan: CGSize = .zero
    @State private var panBase: CGSize = .zero
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.displayScale) private var displayScale
    @Environment(\.horizontalSizeClass) private var sizeClass
    @Environment(\.preferredPencilDoubleTapAction) private var pencilDoubleTap
    @FocusState private var keyboard: Bool

    enum Panel { case compact, medium, large }

    var body: some View {
        GeometryReader { root in
            NavigationStack {
                Group {
                    if sizeClass == .regular {
                        // iPad, and wide iPhones in landscape: the inspector
                        // as a sidebar beside the photograph.
                        HStack(spacing: 0) {
                            VStack(spacing: 0) {
                                stage
                                if let session = editor.cropSession {
                                    CropBar(editor: editor, session: session).frame(maxWidth: 720)
                                        .frame(maxWidth: .infinity).background(.regularMaterial)
                                }
                            }
                            Divider()
                            sidebar.frame(width: min(400, max(320, root.size.width * 0.34)))
                        }
                    } else {
                        VStack(spacing: 0) {
                            stage
                            if let session = editor.cropSession {
                                CropBar(editor: editor, session: session)
                            } else {
                                inspectorPanel(height: root.size.height)
                            }
                        }
                    }
                }
                .background(Color.black.opacity(0.92))
                .toolbar { toolbar }
                .toolbarBackground(.visible, for: .navigationBar)
                .navigationBarTitleDisplayMode(.inline)
            }
            .task {
                let long = Int(max(root.size.width, root.size.height + root.safeAreaInsets.top + root.safeAreaInsets.bottom) * displayScale)
                await editor.start(screenLongSide: long)
            }
        }
        .preferredColorScheme(.dark)
        .focusedSceneValue(\.editorActions, EditorActions(
            editor: editor, tabs: InspectorTabs.tabs(editor), tab: tab,
            openPhotos: { showPhotos = true }, openFiles: { showFiles = true },
            export: { showExport = true },
            exportLut: { editor.exportLut { url in exported = (url, .files) } },
            crop: toggleCrop,
            showTab: { t in tab = t; if panel == .compact { panel = .medium } }))
        .photosPicker(isPresented: $showPhotos, selection: $pickerItem, matching: .images, preferredItemEncoding: .current)
        .onChange(of: pickerItem) { _, item in
            guard let item else { return }
            pickerItem = nil
            Task {
                do {
                    guard let picked = try await item.loadTransferable(type: PickedFile.self) else { return }
                    await editor.open(picked.url)
                    try? FileManager.default.removeItem(at: picked.url.deletingLastPathComponent())
                } catch {
                    editor.message = Message(text: tr("Couldn’t open the photo: {message}", ["message": error.localizedDescription]), error: true)
                }
            }
        }
        .fileImporter(isPresented: $showFiles, allowedContentTypes: [.rawImage, .image]) { result in
            if case .success(let url) = result { Task { await editor.open(url) } }
        }
        .sheet(isPresented: $showExport) {
            ExportSheet(editor: editor) { destination in
                editor.export { url in
                    if destination == .photos { await editor.saveToPhotos(url) } else { exported = (url, destination) }
                }
            }
            .presentationDetents([.medium, .large])
        }
        .sheet(item: Binding(get: { exported.map { ExportedItem(url: $0.url, to: $0.to) } }, set: { if $0 == nil { exported = nil } })) { item in
            if item.to == .files {
                DocumentExporter(url: item.url) { saved in
                    exported = nil
                    if saved { editor.message = Message(text: tr("Saved to Files")) }
                }
            } else {
                ShareSheet(url: item.url).presentationDetents([.medium, .large])
            }
        }
        .onChange(of: scenePhase) { _, phase in if phase == .background { editor.saveNow() } }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didReceiveMemoryWarningNotification)) { _ in editor.releaseMemory() }
    }

    private struct ExportedItem: Identifiable {
        let url: URL
        let to: ExportDestination
        var id: String { url.path + to.rawValue }
    }

    // MARK: The photograph

    @ViewBuilder
    private var stage: some View {
        GeometryReader { geo in
            ZStack {
                if let error = editor.startupError {
                    ContentUnavailableView("The engine didn’t start", systemImage: "exclamationmark.triangle", description: Text(error))
                } else if let session = editor.cropSession, let frame = editor.frame {
                    CropStage(image: frame.image, session: session)
                } else if editor.showingOriginal, let original = editor.original {
                    presented(original)
                } else if let frame = editor.frame {
                    presented(frame.image)
                        .scaleEffect(zoom)
                        .offset(pan)
                } else if editor.photo == nil && editor.catalog != nil {
                    emptyState
                } else {
                    ProgressView(editor.status.isEmpty ? "Starting…" : editor.status).tint(.white).foregroundStyle(.white)
                }
            }
            .frame(width: geo.size.width, height: geo.size.height)
            .clipped()
            .contentShape(Rectangle())
            .gesture(zoomGesture.simultaneously(with: panGesture), including: editor.cropSession == nil ? .all : .subviews)
            .onTapGesture(count: 2) { if editor.cropSession == nil { withAnimation { resetZoom() } } }
            .onLongPressGesture(minimumDuration: 0.2, maximumDistance: 20) {} onPressingChanged: { pressing in
                if editor.cropSession == nil && editor.frame != nil { editor.holdOriginal(pressing) }
            }
            // Apple Pencil: squeeze shows the original while held; double-tap
            // switches to it and back, unless the user turned double-tap off.
            .onPencilSqueeze { phase in
                guard editor.cropSession == nil, editor.frame != nil else { return }
                switch phase {
                case .active: editor.holdOriginal(true)
                case .ended, .failed: editor.holdOriginal(false)
                }
            }
            .onPencilDoubleTap { _ in
                guard pencilDoubleTap != .ignore, editor.cropSession == nil, editor.frame != nil else { return }
                editor.holdOriginal(!editor.showingOriginal)
            }
            // A hardware keyboard's \ shows the original while held, as on the web.
            .focusable()
            .focused($keyboard)
            .focusEffectDisabled()
            .onKeyPress(keys: ["\\"], phases: [.down, .repeat, .up]) { press in
                guard editor.cropSession == nil, editor.frame != nil else { return .ignored }
                if press.phase == .down { editor.holdOriginal(true) } else if press.phase == .up { editor.holdOriginal(false) }
                return .handled
            }
            .onAppear { keyboard = true }
            .overlay(alignment: .top) { banner }
            .overlay(alignment: .bottomLeading) {
                if editor.busy && editor.frame != nil {
                    ProgressView().controlSize(.small).tint(.white).padding(10)
                }
            }
            .overlay(alignment: .topLeading) {
                if editor.showingOriginal { Text("Original").font(.caption.weight(.semibold)).padding(6).background(.ultraThinMaterial, in: Capsule()).padding(10) }
            }
            .onChange(of: geo.size, initial: true) { _, size in report(size) }
            .onChange(of: zoom) { _, _ in report(geo.size) }
        }
    }

    private func report(_ size: CGSize) {
        editor.updateViewport(width: size.width * displayScale, height: size.height * displayScale, zoom: zoom)
    }

    private func presented(_ image: CGImage) -> some View {
        let out = Crop.outputSize(editor.crop, editor.rotation, image.width, image.height)
        let key = editor.sourceSize.flatMap { textures.key(editor.border, film: editor.edit.film, size: Crop.outputSize(editor.crop, editor.rotation, $0.0, $0.1)) }
        let vignette = ["amount", "midpoint", "roundness", "feather"].map { editor.get("vignette.\($0)")?.number ?? 0 }
        return PresentedPhoto(image: image, crop: editor.crop, rotation: editor.rotation, flip: editor.flip, out: out,
                              border: editor.border, texture: key.flatMap { textures.images[$0] }, vignette: vignette)
            .padding(12)
            .task(id: key) { if let key, editor.border.enabled { textures.want(key, editor: editor) } }
            .accessibilityLabel(editor.photo?.name ?? "Photo")
    }

    private var emptyState: some View {
        VStack(spacing: 16) {
            Image(systemName: "camera.filters").font(.system(size: 44)).foregroundStyle(.secondary)
            Text("Open a photo to develop it on film.").foregroundStyle(.secondary)
            HStack {
                Button("Photos") { showPhotos = true }.buttonStyle(.borderedProminent)
                Button("Files") { showFiles = true }.buttonStyle(.bordered)
                Button("Sample") { Task { await editor.openSample() } }.buttonStyle(.bordered)
            }
        }
    }

    @ViewBuilder
    private var banner: some View {
        if let message = editor.message {
            HStack(spacing: 10) {
                if editor.exporting, let p = editor.exportProgress, p.total > 0 {
                    ProgressView(value: Double(p.done), total: Double(p.total)).frame(width: 60)
                } else if editor.exporting {
                    ProgressView().controlSize(.small)
                }
                Text(message.text).font(.callout).foregroundStyle(message.error ? .red : .primary)
                if message.cancellable && editor.exporting {
                    Button("Cancel") { editor.cancelExport() }.font(.callout.weight(.semibold))
                } else if let file = message.file {
                    ShareLink(item: file) { Image(systemName: "square.and.arrow.up") }
                }
                if !editor.exporting {
                    Button { editor.message = nil } label: { Image(systemName: "xmark").font(.caption) }.accessibilityLabel("Dismiss")
                }
            }
            .padding(.horizontal, 14).padding(.vertical, 10)
            .background(.regularMaterial, in: Capsule())
            .padding(.top, 8)
            .task(id: message.id) {
                guard !message.error, !message.cancellable else { return }
                try? await Task.sleep(for: .seconds(4))
                if editor.message?.id == message.id && !editor.exporting { editor.message = nil }
            }
        }
    }

    private var zoomGesture: some Gesture {
        MagnifyGesture()
            .onChanged { v in zoom = min(max(zoomBase * v.magnification, 1), 8) }
            .onEnded { _ in
                zoomBase = zoom
                if zoom <= 1.01 { withAnimation { resetZoom() } }
            }
    }

    private var panGesture: some Gesture {
        DragGesture(minimumDistance: 10)
            .onChanged { v in
                guard zoom > 1.01 else { return }
                pan = CGSize(width: panBase.width + v.translation.width, height: panBase.height + v.translation.height)
            }
            .onEnded { _ in panBase = pan }
    }

    private func toggleCrop() {
        if editor.cropSession != nil {
            editor.endCrop(apply: true)
        } else if editor.frame != nil && !editor.exporting {
            resetZoom()
            editor.beginCrop()
        }
    }

    private func resetZoom() {
        zoom = 1; zoomBase = 1; pan = .zero; panBase = .zero
    }

    // MARK: The inspector

    private func inspectorPanel(height: CGFloat) -> some View {
        let heights: [Panel: CGFloat] = [.compact: 64, .medium: height * 0.42, .large: height * 0.72]
        let current = dragHeight ?? heights[panel]!
        return VStack(spacing: 0) {
            Capsule().fill(.secondary).frame(width: 36, height: 5).padding(.top, 6).padding(.bottom, 4)
                .frame(maxWidth: .infinity)
                .contentShape(Rectangle())
                .gesture(DragGesture()
                    .onChanged { v in dragHeight = min(max(heights[panel]! - v.translation.height, 64), height * 0.8) }
                    .onEnded { v in
                        let target = heights[panel]! - v.predictedEndTranslation.height
                        panel = heights.min { abs($0.value - target) < abs($1.value - target) }!.key
                        withAnimation(.snappy) { dragHeight = nil }
                    })
                .accessibilityLabel("Resize controls")
                .accessibilityAction { panel = panel == .large ? .compact : panel == .compact ? .medium : .large }
            tabBar.padding(.bottom, 6)
            if current > 90 {
                InspectorView(editor: editor, tab: tab)
                    .frame(maxHeight: .infinity)
            }
        }
        .frame(height: current)
        .background(.regularMaterial)
        .animation(.snappy, value: panel)
    }

    private var tabBar: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(InspectorTabs.tabs(editor), id: \.self) { t in
                    Button(tr(t)) {
                        tab = t
                        if panel == .compact { withAnimation(.snappy) { panel = .medium } }
                    }
                    .buttonStyle(.bordered)
                    .tint(t == tab ? .accentColor : .secondary)
                    .controlSize(.small)
                }
            }
            .padding(.horizontal, 12)
        }
    }

    /// The inspector at regular width: always open, beside the photograph.
    private var sidebar: some View {
        VStack(spacing: 0) {
            tabBar.padding(.vertical, 10)
            Divider()
            InspectorView(editor: editor, tab: tab).frame(maxHeight: .infinity)
        }
        .background(.regularMaterial)
        .disabled(editor.cropSession != nil)
        .opacity(editor.cropSession != nil ? 0.4 : 1)
    }

    // MARK: The toolbar

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) {
            Menu {
                Button("Photos", systemImage: "photo.on.rectangle") { showPhotos = true }
                Button("Files", systemImage: "folder") { showFiles = true }
                Button("Sample Photo", systemImage: "photo") { Task { await editor.openSample() } }
            } label: {
                Label("Open", systemImage: "plus")
            }
            .disabled(editor.catalog == nil || editor.exporting || editor.cropSession != nil)
        }
        ToolbarItemGroup(placement: .topBarTrailing) {
            if editor.cropSession == nil {
                Button("Undo", systemImage: "arrow.uturn.backward") { editor.undo() }.disabled(!editor.canUndo)
                Button("Redo", systemImage: "arrow.uturn.forward") { editor.redo() }.disabled(!editor.canRedo)
                Button("Crop", systemImage: "crop.rotate") { toggleCrop() }.disabled(editor.frame == nil || editor.exporting)
                Button("Export", systemImage: "square.and.arrow.up") { showExport = true }.disabled(editor.frame == nil || editor.exporting)
                more
            }
        }
    }

    private var more: some View {
        Menu {
            Toggle("Advanced Controls", isOn: $editor.advanced)
            Toggle("Stock Previews", isOn: $editor.stockPreviews)
            Toggle("Negs-Built Stocks", isOn: $editor.showNegsBuilt)
            Picker("Fotufilm Films", selection: $editor.fotufilmFilms) {
                Text("All").tag("all")
                Text("With Data Sheets").tag("datasheets")
                Text("None").tag("none")
            }
            Divider()
            Button("Export LUT…", systemImage: "cube") {
                editor.exportLut { url in exported = (url, .files) }
            }
            .disabled(editor.catalog == nil || editor.exporting)
            // The interface language is iOS's: Settings › Negs › Language.
            Button("Language", systemImage: "globe") {
                if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
            }
            Divider()
            Button("Reset Adjustments", systemImage: "arrow.counterclockwise", role: .destructive) { editor.resetAdjustments() }
                .disabled(editor.photo == nil)
        } label: {
            Label("More", systemImage: "ellipsis")
        }
    }
}

/// Crop mode's controls: aspect, turn, mirror, straighten, reset, done.
private struct CropBar: View {
    let editor: Editor
    @Bindable var session: CropSession

    var body: some View {
        VStack(spacing: 14) {
            HStack {
                Button("Cancel") { editor.endCrop(apply: false) }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("Reset") { session.reset() }
                Spacer()
                Button("Done") { editor.endCrop(apply: true) }.buttonStyle(.borderedProminent).keyboardShortcut(.defaultAction)
            }
            HStack {
                Text("Straighten").font(.callout)
                Slider(value: Binding(get: { session.settings.angle }, set: { session.straighten($0) }), in: -45...45) { editing in
                    if !editing { session.endStraighten() }
                }
                Text(String(format: "%.1f°", session.settings.angle)).monospacedDigit().frame(width: 56, alignment: .trailing)
                    .onTapGesture(count: 2) { session.straighten(0); session.endStraighten() }
            }
            HStack(spacing: 24) {
                Menu {
                    Picker("Aspect", selection: Binding(get: { session.settings.aspect }, set: { session.choose($0) })) {
                        ForEach(Crop.aspects, id: \.0) { Text($0.1).tag($0.0) }
                    }
                    if session.settings.aspect != "freeform" && session.settings.aspect != "square" {
                        Divider()
                        Button("Landscape", systemImage: "rectangle") { session.orient(portrait: false) }
                        Button("Portrait", systemImage: "rectangle.portrait") { session.orient(portrait: true) }
                    }
                } label: {
                    Label(Crop.aspects.first { $0.0 == session.settings.aspect }?.1 ?? "Aspect", systemImage: "aspectratio")
                        .lineLimit(1)
                }
                Spacer()
                Button("Rotate", systemImage: "rotate.right") { editor.rotate(1) }.labelStyle(.iconOnly)
                Button("Flip", systemImage: "arrow.left.and.right.righttriangle.left.righttriangle.right") { editor.toggleFlip() }.labelStyle(.iconOnly)
            }
        }
        .padding()
        .background(.regularMaterial)
    }
}
