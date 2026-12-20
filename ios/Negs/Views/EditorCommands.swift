import SwiftUI

/// What the menu bar and keyboard shortcuts act on: the editor in the
/// focused window, and the parts of its screen that live in the view.
struct EditorActions {
    let editor: Editor
    let tabs: [String]
    let tab: String
    let openPhotos: () -> Void
    let openFiles: () -> Void
    let export: () -> Void
    let exportLut: () -> Void
    let crop: () -> Void
    let showTab: (String) -> Void
}

extension FocusedValues {
    @Entry var editorActions: EditorActions?
}

/// iPadOS's menu bar, and the shortcuts a hardware keyboard shows when ⌘ is
/// held. Plain-letter keys (the web's C and R) would fire while typing in
/// the stock search, so every command here takes ⌘; `\` (hold for the
/// original) is a key press on the photograph instead.
struct EditorCommands: Commands {
    @FocusedValue(\.editorActions) private var actions

    private var editor: Editor? { actions?.editor }
    private var cropping: Bool { editor?.cropSession != nil }
    private var idle: Bool { editor?.catalog != nil && editor?.exporting == false && !cropping }
    private var developed: Bool { idle && editor?.frame != nil }

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            Button(tr("Open from Photos…")) { actions?.openPhotos() }
                .keyboardShortcut("o")
                .disabled(!idle)
            Button(tr("Open from Files…")) { actions?.openFiles() }
                .keyboardShortcut("o", modifiers: [.command, .shift])
                .disabled(!idle)
        }
        CommandGroup(replacing: .undoRedo) {
            Button(tr("Undo")) { editor?.undo() }
                .keyboardShortcut("z")
                .disabled(cropping || editor?.canUndo != true)
            Button(tr("Redo")) { editor?.redo() }
                .keyboardShortcut("z", modifiers: [.command, .shift])
                .disabled(cropping || editor?.canRedo != true)
        }
        CommandGroup(replacing: .importExport) {
            Button(tr("Export…")) { actions?.export() }
                .keyboardShortcut("e")
                .disabled(!developed)
            Button(tr("Export LUT…")) { actions?.exportLut() }
                .keyboardShortcut("e", modifiers: [.command, .option])
                .disabled(!idle)
        }
        CommandMenu(tr("Photo")) {
            Button(cropping ? tr("Finish Crop") : tr("Crop")) { actions?.crop() }
                .keyboardShortcut("k")
                .disabled(editor?.frame == nil || editor?.exporting != false)
            Button(tr("Rotate Right")) { editor?.rotate(1) }
                .keyboardShortcut("r")
                .disabled(editor?.frame == nil)
            Button(tr("Rotate Left")) { editor?.rotate(-1) }
                .keyboardShortcut("r", modifiers: [.command, .shift])
                .disabled(editor?.frame == nil)
            Button(tr("Flip Horizontally")) { editor?.toggleFlip() }
                .disabled(editor?.frame == nil)
            Divider()
            Button(tr("Reset Adjustments"), role: .destructive) { editor?.resetAdjustments() }
                .disabled(!idle || editor?.photo == nil)
        }
        CommandGroup(before: .toolbar) {
            if let actions {
                ForEach(Array(actions.tabs.prefix(9).enumerated()), id: \.element) { i, t in
                    Button(tr(t)) { actions.showTab(t) }
                        .keyboardShortcut(KeyEquivalent(Character(String(i + 1))))
                        .disabled(cropping)
                }
                Divider()
            }
        }
    }
}
