import SwiftUI
import UIKit

enum ExportDestination: String, Identifiable {
    case photos, files, share
    var id: String { rawValue }
}

/// What the export writes, and where it goes (Android ExportSheet.kt).
struct ExportSheet: View {
    @Bindable var editor: Editor
    let start: (ExportDestination) -> Void
    @Environment(\.dismiss) private var dismiss

    private static let edges = [0, 1080, 2048, 3000, 4096, 6000]

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Picker("Format", selection: $editor.exportOptions.format) {
                        ForEach(ExportFormat.allCases) { Text($0.label).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    if editor.exportOptions.format == .jpeg {
                        Stepper(value: $editor.exportOptions.jpegQuality, in: 50...100, step: 1) {
                            Text(verbatim: "\(tr("Quality")) \(editor.exportOptions.jpegQuality)")
                        }
                    } else {
                        Picker("Bit depth", selection: $editor.exportOptions.bitDepth) {
                            Text("8-bit").tag(8)
                            Text("16-bit").tag(16)
                        }
                    }
                    Picker("Color space", selection: $editor.exportOptions.colorSpace) {
                        ForEach(ExportColorSpace.allCases) { Text($0.label).tag($0) }
                    }
                    Picker("Size", selection: $editor.exportOptions.longEdge) {
                        ForEach(Self.edges, id: \.self) { Text($0 == 0 ? tr("Full size") : tr("{n} px long edge", ["n": $0])).tag($0) }
                    }
                    Toggle("Copy camera metadata", isOn: $editor.exportOptions.copyMetadata)
                } footer: {
                    if let size = editor.outputSize {
                        let (w, h) = size
                        let (ow, oh) = editor.exportOptions.outputDimensions(w, h)
                        Text(editor.border.exported(w, h) ? tr("{width} × {height} px, plus the border", ["width": ow, "height": oh]) : tr("{width} × {height} px", ["width": ow, "height": oh]))
                    }
                }
                Section {
                    destination(.photos, "Save to Photos", "photo.on.rectangle")
                    destination(.files, "Save to Files", "folder")
                    destination(.share, "Share…", "square.and.arrow.up")
                }
            }
            .navigationTitle("Export")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }

    private func destination(_ d: ExportDestination, _ title: String, _ icon: String) -> some View {
        Button {
            dismiss()
            start(d)
        } label: {
            Label(tr(title), systemImage: icon)
        }
        .disabled(editor.exporting || editor.photo == nil)
    }
}

/// Files' save panel for an exported file.
struct DocumentExporter: UIViewControllerRepresentable {
    let url: URL
    let done: (Bool) -> Void

    func makeUIViewController(context: Context) -> UIDocumentPickerViewController {
        let picker = UIDocumentPickerViewController(forExporting: [url], asCopy: true)
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ controller: UIDocumentPickerViewController, context: Context) {}
    func makeCoordinator() -> Coordinator { Coordinator(done: done) }

    final class Coordinator: NSObject, UIDocumentPickerDelegate {
        let done: (Bool) -> Void
        init(done: @escaping (Bool) -> Void) { self.done = done }
        func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) { done(true) }
        func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { done(false) }
    }
}

/// The share sheet for an exported file, or a preset and its link.
struct ShareSheet: UIViewControllerRepresentable {
    let items: [Any]
    init(url: URL) { items = [url] }
    init(items: [Any]) { self.items = items }
    func makeUIViewController(context: Context) -> UIActivityViewController {
        UIActivityViewController(activityItems: items, applicationActivities: nil)
    }
    func updateUIViewController(_ controller: UIActivityViewController, context: Context) {}
}
