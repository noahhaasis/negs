import SwiftUI
import UniformTypeIdentifiers

/// The Presets tab (Android PresetsPane, macOS PresetInspector): the
/// presets as tiles, each the photograph developed through it, its name,
/// and its film and paper. A tap applies one; the one applied or saved last
/// is ringed. Holding a tile offers rename, share, save, move and delete.
struct PresetsPane: View {
    @Bindable var editor: Editor
    @Environment(\.displayScale) private var displayScale
    @State private var naming: Naming?
    @State private var deleting: PresetFile?
    @State private var importing = false
    @State private var saving: URL?
    @State private var sharing: SharedPreset?

    private let columns = [GridItem(.adaptive(minimum: 150), spacing: 12)]

    private struct Naming: Identifiable {
        let id = UUID()
        let preset: PresetFile?
        var text: String
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 10) {
                    Button("New Preset", systemImage: "plus") { naming = Naming(preset: nil, text: editor.suggestedPresetName) }
                        .buttonStyle(.borderedProminent)
                    Button("Import…", systemImage: "square.and.arrow.down") { importing = true }
                        .buttonStyle(.bordered)
                    // Reads the clipboard only when tapped, so iOS doesn't ask.
                    // A link copied from a share sheet is a URL; from a message, text.
                    PasteButton(supportedContentTypes: [.url, .plainText]) { providers in
                        Task { @MainActor in
                            var texts: [String] = []
                            for provider in providers {
                                if provider.canLoadObject(ofClass: URL.self),
                                   let url = try? await provider.loadObject(ofClass: URL.self) { texts.append(url.absoluteString) }
                                else if provider.canLoadObject(ofClass: String.self),
                                        let text = try? await provider.loadObject(ofClass: String.self) { texts.append(text) }
                            }
                            if !texts.contains(where: { editor.importPresetLink($0) }) {
                                editor.message = Message(text: tr("The clipboard has no preset link."), error: true)
                            }
                        }
                    }
                    .labelStyle(.iconOnly)
                    .buttonBorderShape(.capsule)
                    .accessibilityLabel("Paste Preset Link")
                }
                .disabled(!editor.canChangePresets)

                if editor.presets.isEmpty {
                    Text(tr("A preset keeps a film, a paper and the Lab settings, to use again on other photos. Save this look with New preset, or import presets made in Negs or spektrafilm."))
                        .font(.footnote).foregroundStyle(.secondary)
                } else {
                    LazyVGrid(columns: columns, spacing: 14) {
                        ForEach(editor.presets, id: \.url) { tile($0) }
                    }
                    Text(tr("tap to apply · hold for more")).font(.caption2).foregroundStyle(.tertiary)
                        .frame(maxWidth: .infinity)
                }
            }
            .padding(.horizontal)
            .padding(.bottom, 24)
        }
        .fileImporter(isPresented: $importing, allowedContentTypes: [.json], allowsMultipleSelection: true) { result in
            if case .success(let urls) = result { editor.importPresets(urls) }
        }
        .alert(naming?.preset == nil ? tr("New preset") : tr("Rename preset"),
               isPresented: Binding(get: { naming != nil }, set: { if !$0 { naming = nil } }), presenting: naming) { n in
            TextField("Name", text: Binding(get: { naming?.text ?? "" }, set: { naming?.text = $0 }))
            Button(n.preset == nil ? tr("Save") : tr("Rename")) {
                let name = naming?.text ?? ""
                if let preset = n.preset { if name != preset.name { editor.renamePreset(preset, to: name) } }
                else { editor.newPreset(name) }
            }
            .disabled(editor.presetNameProblem(naming?.text ?? "", renaming: n.preset) != nil)
            Button("Cancel", role: .cancel) {}
        } message: { n in
            Text(editor.presetNameProblem(naming?.text ?? "", renaming: n.preset) ?? "")
        }
        .confirmationDialog(deleting.map { tr("Delete “{name}”?", ["name": $0.name]) } ?? "",
                            isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
                            titleVisibility: .visible, presenting: deleting) { preset in
            Button("Delete", role: .destructive) { editor.deletePreset(preset) }
        } message: { _ in
            Text(tr("The preset is removed from Negs. The photo you’re editing keeps its settings."))
        }
        .sheet(item: Binding(get: { saving.map { SavedFile(url: $0) } }, set: { if $0 == nil { saving = nil } })) { file in
            DocumentExporter(url: file.url) { _ in saving = nil }
        }
        .sheet(item: $sharing) { shared in
            ShareSheet(items: shared.items).presentationDetents([.medium, .large])
        }
    }

    private struct SavedFile: Identifiable { let url: URL; var id: URL { url } }
    private struct SharedPreset: Identifiable { let id = UUID(); let items: [Any] }

    private func tile(_ preset: PresetFile) -> some View {
        let status = editor.presetStatus[preset]
        let ringed = editor.appliedPreset == PresetName.key(preset.name)
        let thumb = editor.presetThumbnails[preset.url]
        let index = editor.presets.firstIndex(of: preset) ?? 0
        return Button {
            if case .valid? = status { editor.applyPreset(preset) }
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                Color.secondary.opacity(0.15)
                    .aspectRatio(1.3, contentMode: .fit)
                    .overlay {
                        switch status {
                        case .invalid(let reason)?:
                            Text(reason).font(.caption2).foregroundStyle(.red).padding(6)
                        case .valid?:
                            if let thumb { Image(decorative: thumb.image, scale: 1).resizable().scaledToFill() }
                            else if editor.photo != nil { ProgressView() }
                        case nil:
                            ProgressView()
                        }
                    }
                    .clipped()
                    .clipShape(RoundedRectangle(cornerRadius: 8))
                    .overlay(RoundedRectangle(cornerRadius: 8).stroke(ringed ? Color.accentColor : .clear, lineWidth: 3))
                Text(preset.name).font(.caption.weight(.semibold)).lineLimit(1)
                    .foregroundStyle(ringed ? Color.accentColor : Color.primary)
                if case .valid(let film, let paper, let scan, _)? = status {
                    let catalog = editor.catalog
                    Text(catalog?.stock(film)?.name ?? film).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                    Group {
                        if scan { Text(tr("scanned directly")).italic() }
                        else { Text(tr("printed on {paper}", ["paper": catalog?.stock(paper)?.name ?? paper])) }
                    }
                    .font(.caption2).foregroundStyle(.tertiary).lineLimit(1)
                }
            }
        }
        .buttonStyle(.plain)
        .disabled(!editor.canChangePresets)
        .contextMenu {
            if case .valid? = status { Button("Apply", systemImage: "checkmark") { editor.applyPreset(preset) } }
            Button("Rename…", systemImage: "pencil") { naming = Naming(preset: preset, text: preset.name) }
            Button("Share…", systemImage: "square.and.arrow.up") {
                if let shared = editor.presetForSharing(preset) { sharing = SharedPreset(items: [shared.file] + (shared.link.map { [$0] } ?? [])) }
            }
            Button("Save to Files…", systemImage: "folder") { saving = editor.presetForSharing(preset)?.file }
            if index > 0 { Button("Move Earlier", systemImage: "arrow.up") { editor.movePreset(preset, by: -1) } }
            if index < editor.presets.count - 1 { Button("Move Later", systemImage: "arrow.down") { editor.movePreset(preset, by: 1) } }
            Button("Delete…", systemImage: "trash", role: .destructive) { deleting = preset }
        }
        .task(id: editor.presetTileKey(preset)) {
            editor.wantPresetThumbnail(preset, longSide: Int(200 * displayScale))
        }
        .accessibilityAddTraits(ringed ? .isSelected : [])
    }
}
