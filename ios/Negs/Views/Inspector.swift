import SwiftUI

/// The inspector's tabs and their contents (Android Inspector.kt, web/app.js TABS).
@MainActor
enum InspectorTabs {
    static func tabs(_ editor: Editor) -> [String] {
        let order = ["Prep", "Stock"] + (Controls.lab + Controls.output).map(\.tab) + ["Presets"]
        var seen = Set<String>()
        return order.filter { seen.insert($0).inserted }.filter { tab in
            // Scan is all advanced: it shows with Advanced, or once changed.
            tab != "Scan" || editor.advanced || Controls.all.filter { $0.tab == "Scan" }
                .contains { $0.groups.contains { $0.controls.contains { modified(editor, $0) } } }
        }
    }

    static func modified(_ editor: Editor, _ c: Control) -> Bool {
        switch c {
        case .slider(let s): editor.isModified(s.path)
        case .toggle(_, let p, _, _), .choice(_, let p, _, _, _), .colorFilters(let p): editor.isModified(p)
        case .stockLane(_, let p, _, _, _, _, _): editor.get(p) != nil
        case .exposureOffset: abs(editor.exposureOffset) > 1e-6
        default: false
        }
    }

    /// Without Advanced controls: the basics, and whatever was changed.
    static func shows(_ editor: Editor, _ c: Control, basic: Bool) -> Bool {
        if let condition = c.condition {
            let (path, value) = condition
            let v = editor.get(path)
            if let value { if v?.text != value { return false } } else if v?.bool != true { return false }
        }
        switch c {
        case .stockLane(_, _, _, _, _, _, let bw) where editor.filmIsBW && bw == nil: return false
        case .slider(let s) where s.colorOnly && editor.filmIsBW: return false
        case .border(_, _, let styles, _) where !styles.isEmpty && !styles.contains(editor.border.style): return false
        case .matchSwitch where !editor.raw: return false
        case .matchNote: return editor.matchNote != nil
        case .toggle(_, "camera.auto_exposure", _, _), .choice(_, "camera.auto_exposure_method", _, _, _):
            // While matched, the meter only sets where the highlight limit starts.
            if editor.matchActive && !editor.isModified("camera.auto_exposure") && !editor.isModified("camera.auto_exposure_method") { return false }
        default: break
        }
        return editor.advanced || basic || modified(editor, c)
    }

    static func groupShows(_ editor: Editor, _ g: ControlGroup) -> Bool {
        if g.colorFilter { return editor.filmIsBW || (editor.get("camera.color_filter")?.text ?? "none") != "none" }
        let enabled = g.enable.map(editor.isModified) ?? false
        return editor.advanced || g.basic > 0 || enabled || g.controls.contains { modified(editor, $0) }
    }
}

struct InspectorView: View {
    @Bindable var editor: Editor
    let tab: String
    @State private var open: [String: Bool] = [:]

    var body: some View {
        if tab == "Stock" {
            StockPane(editor: editor)
        } else if tab == "Presets" {
            PresetsPane(editor: editor)
        } else {
            List {
                ForEach(Controls.all.filter { $0.tab == tab && (!$0.raw || editor.raw) }, id: \.title) { section in
                    sectionView(section)
                }
            }
            .listStyle(.insetGrouped)
            .scrollContentBackground(.hidden)
        }
    }

    @ViewBuilder
    private func sectionView(_ section: ControlSection) -> some View {
        let skipped = section.print && editor.scanFilm
        Section {
            ForEach(section.controls.filter { InspectorTabs.shows(editor, $0, basic: !$0.advanced) }, id: \.key) { c in
                ControlRow(editor: editor, control: c).disabled(skipped)
            }
            ForEach(section.groups.filter { InspectorTabs.groupShows(editor, $0) }, id: \.title) { group in
                let id = "\(section.title)/\(group.title)"
                let isOpen = open[id] ?? group.open
                let active = group.enable.map { editor.get($0)?.bool == true } ?? true
                GroupHeader(editor: editor, group: group, open: isOpen) { open[id] = !isOpen }.disabled(skipped)
                if isOpen {
                    let shown = group.controls.enumerated().filter { InspectorTabs.shows(editor, $0.element, basic: $0.offset < group.basic) }.map(\.element)
                    ForEach(shown, id: \.key) { c in
                        ControlRow(editor: editor, control: c).disabled(!active || skipped).padding(.leading, 12)
                    }
                }
            }
        } header: {
            Text(tr(section.title))
        } footer: {
            if skipped, let footer = section.footer { Text(tr(footer)) }
        }
    }
}

private struct GroupHeader: View {
    let editor: Editor
    let group: ControlGroup
    let open: Bool
    let toggle: () -> Void

    var body: some View {
        HStack {
            Button(action: toggle) {
                HStack(spacing: 6) {
                    Image(systemName: "chevron.right").font(.caption.weight(.semibold)).rotationEffect(.degrees(open ? 90 : 0))
                    Text(tr(group.title)).font(.body.weight(.medium))
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            Spacer()
            if let enable = group.enable {
                Toggle(tr(group.title), isOn: Binding(get: { editor.get(enable)?.bool == true }, set: { editor.set(enable, .bool($0)) }))
                    .labelsHidden()
            }
        }
    }
}

/// One control: a slider, switch, menu or action.
struct ControlRow: View {
    @Bindable var editor: Editor
    let control: Control
    @State private var help: String?

    var body: some View {
        switch control {
        case .slider(let s):
            ValueSlider(label: s.label, value: editor.get(s.path)?.number ?? s.min, min: s.min, max: s.max, step: s.step,
                        modified: editor.isModified(s.path),
                        reset: { editor.set(s.path, editor.defaultValue(s.path) ?? .null) },
                        change: { editor.set(s.path, .number($0), interactive: true) },
                        settle: { editor.settle() })
        case .toggle(let label, let path, _, let helpText):
            Toggle(isOn: Binding(get: { editor.get(path)?.bool == true }, set: { editor.set(path, .bool($0)) })) {
                Labelled(label, help: helpText)
            }
        case .choice(let label, let path, let options, _, _):
            Picker(label, selection: Binding(get: { editor.get(path)?.text ?? options.first ?? "" }, set: { editor.set(path, .string($0)) })) {
                ForEach(options, id: \.self) { Text(tr(Controls.optionTitle($0))).tag($0) }
            }
        case .matchSwitch(let label, let helpText):
            Toggle(isOn: Binding(get: { editor.match != nil }, set: { editor.setMatch($0) })) { Labelled(label, help: helpText) }
        case .exposureOffset(let label):
            ValueSlider(label: label, value: editor.exposureOffset, min: -3, max: 3, step: 0.05, modified: abs(editor.exposureOffset) > 1e-6,
                        reset: { editor.setExposureOffset(0, interactive: false) },
                        change: { editor.setExposureOffset($0, interactive: true) },
                        settle: { editor.settle() })
        case .matchNote:
            if let note = editor.matchNote { Text(note).font(.footnote).foregroundStyle(.secondary) }
        case .action(let label, _, let helpText):
            HStack {
                Button(label) { editor.balancePrint() }.disabled(editor.balancing)
                if editor.balancing { ProgressView().padding(.leading, 4) }
                Spacer()
                HelpButton(title: label, help: helpText)
            }
        case .stockLane(let label, let path, let index, let lo, let hi, let step, let bw):
            let values = editor.stockValues(path)
            ValueSlider(label: editor.filmIsBW ? (bw ?? label) : label, value: values.indices.contains(index) ? values[index] : lo,
                        min: lo, max: hi, step: step, modified: editor.get(path) != nil,
                        reset: { editor.set(path, .null) },
                        change: { editor.setStock(path, index, $0, interactive: true) },
                        settle: { editor.settle() })
        case .colorFilters(let path):
            ColorFilterRow(editor: editor, path: path)
        case .border(let label, let field, _, let helpText):
            BorderRow(editor: editor, label: label, field: field, help: helpText)
        }
    }
}

struct Labelled: View {
    let label: String
    let help: String?
    init(_ label: String, help: String?) { self.label = label; self.help = help }
    var body: some View {
        HStack(spacing: 4) {
            Text(tr(label))
            HelpButton(title: label, help: help)
        }
    }
}

struct HelpButton: View {
    let title: String
    let help: String?
    @State private var shown = false
    var body: some View {
        if let help {
            Button { shown = true } label: { Image(systemName: "info.circle").foregroundStyle(.secondary) }
                .buttonStyle(.borderless)
                .accessibilityLabel(tr("About {label}", ["label": tr(title)]))
                .popover(isPresented: $shown) {
                    Text(tr(help)).font(.callout).padding().frame(idealWidth: 300).presentationCompactAdaptation(.popover)
                }
        }
    }
}

/// A slider with its value; a double tap on the label sets the default again.
struct ValueSlider: View {
    let label: String
    let value: Double
    let min: Double
    let max: Double
    let step: Double
    var modified = false
    let reset: () -> Void
    let change: (Double) -> Void
    let settle: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack {
                Text(tr(label)).foregroundStyle(modified ? Color.primary : Color.primary.opacity(0.85))
                if modified { Circle().fill(.tint).frame(width: 5, height: 5) }
                Spacer()
                Text(Controls.format(value, step: step)).monospacedDigit().foregroundStyle(.secondary)
            }
            .contentShape(Rectangle())
            .onTapGesture(count: 2) { reset() }
            Slider(value: Binding(get: { Swift.min(Swift.max(value, min), max) },
                                  set: { change(Controls.snap($0, min: min, max: max, step: step)) }),
                   in: min...max) { editing in
                if !editing { settle() }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityAdjustableAction { direction in
            let next = direction == .increment ? value + step : value - step
            change(Controls.snap(next, min: min, max: max, step: step))
            settle()
        }
    }
}

private struct ColorFilterRow: View {
    let editor: Editor
    let path: String

    var body: some View {
        let current = editor.get(path)?.text ?? "none"
        let glasses = editor.catalog?.colorFilters ?? []
        VStack(alignment: .leading, spacing: 6) {
            Picker("Filter", selection: Binding(get: { current }, set: { editor.set(path, .string($0)) })) {
                ForEach(glasses, id: \.key) { g in
                    Text(g.glass.isEmpty ? tr(g.name) : "\(tr(g.name)) · \(g.glass)").tag(g.key)
                }
            }
            if let effect = Controls.colorFilterEffects[current] {
                Text(tr(effect)).font(.footnote).foregroundStyle(.secondary)
            }
        }
    }
}

private struct BorderRow: View {
    let editor: Editor
    let label: String
    let field: BorderField
    let help: String?

    var body: some View {
        let b = editor.border
        switch field {
        case .enabled: toggle(b.enabled) { $0.enabled = $1 }
        case .export: toggle(b.export) { $0.export = $1 }
        case .instagram: toggle(b.instagram) { $0.instagram = $1 }
        case .style:
            Picker(selection: Binding(get: { b.style }, set: { s in editor.updateBorder { $0.style = s } })) {
                ForEach(BorderStyle.allCases, id: \.self) { Text(tr($0.title)).tag($0) }
            } label: { Labelled(label, help: help) }
            if b.style == .strip35, let size = editor.outputSize, !b.fits(size.0, size.1) {
                Text("35mm needs a 3:2 or 3:4 photograph. Crop it to show the strip.").font(.footnote).foregroundStyle(.secondary)
            }
        case .width: percent(b.width, max: 0.2) { $0.width = $1 }
        case .filmWidth: percent(b.filmWidth, max: 0.2) { $0.filmWidth = $1 }
        case .line: percent(b.line, max: 0.02) { $0.line = $1 }
        case .color: swatches(b.color) { $0.color = $1 }
        case .lineColor: swatches(b.lineColor) { $0.lineColor = $1 }
        }
    }

    private func toggle(_ on: Bool, _ set: @escaping (inout BorderSettings, Bool) -> Void) -> some View {
        Toggle(isOn: Binding(get: { on }, set: { v in editor.updateBorder { set(&$0, v) } })) { Labelled(label, help: help) }
    }

    private func percent(_ value: Double, max: Double, _ set: @escaping (inout BorderSettings, Double) -> Void) -> some View {
        ValueSlider(label: "\(label) (%)", value: value * 100, min: 0, max: max * 100, step: 0.1,
                    reset: { editor.updateBorder { set(&$0, BorderSettings().value(for: field)) } },
                    change: { v in editor.updateBorder(interactive: true) { set(&$0, v / 100) } },
                    settle: { editor.settleBorder() })
    }

    private func swatches(_ value: Int, _ set: @escaping (inout BorderSettings, Int) -> Void) -> some View {
        HStack {
            Labelled(label, help: help)
            Spacer()
            ForEach(BorderSettings.swatches, id: \.self) { rgb in
                Button { editor.updateBorder { set(&$0, rgb) } } label: {
                    Circle().fill(Color(rgb: rgb))
                        .overlay(Circle().stroke(rgb == value ? Color.accentColor : Color.secondary.opacity(0.5), lineWidth: rgb == value ? 3 : 1))
                        .frame(width: 26, height: 26)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(BorderSettings.hex(rgb))
            }
        }
    }
}

extension BorderSettings {
    func value(for field: BorderField) -> Double {
        switch field {
        case .width: width
        case .filmWidth: filmWidth
        case .line: line
        default: 0
        }
    }
}

extension Color {
    init(rgb: Int) {
        self.init(.sRGB, red: Double((rgb >> 16) & 255) / 255, green: Double((rgb >> 8) & 255) / 255, blue: Double(rgb & 255) / 255)
    }
}
