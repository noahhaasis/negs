import Foundation

/// The inspector's controls on the Prep, Lab and Output tabs: RuntimeParams
/// paths with desktop's titles, ranges and steps (Android Controls.kt, from
/// web/controls.js). Defaults come from the engine's catalog, never from here.
enum Control: Hashable {
    case slider(Slider)
    case toggle(label: String, path: String, whenPath: String? = nil, help: String? = nil)
    case choice(label: String, path: String, options: [String], whenPath: String? = nil, whenValue: String? = nil)
    /// Prep › Match camera brightness, for camera RAWs.
    case matchSwitch(label: String, help: String)
    /// Prep's Exposure as an offset on the match.
    case exposureOffset(label: String)
    /// The match's note under Exposure.
    case matchNote
    /// A command rather than a value.
    case action(label: String, action: String, help: String)
    /// One lane of a grain array that stays null until edited, so the film's
    /// preset applies. B&W films show the lane as `bw`, or hide it when nil.
    case stockLane(label: String, path: String, index: Int, min: Double, max: Double, step: Double, bw: String?)
    /// The glasses for black-and-white film.
    case colorFilters(path: String)
    /// A border setting, outside the params.
    case border(label: String, field: BorderField, styles: [BorderStyle] = [], help: String? = nil)

    struct Slider: Hashable {
        let label: String
        let path: String
        let min: Double
        let max: Double
        let step: Double
        var advanced = false
        var colorOnly = false
        var whenPath: String? = nil
        var whenValue: String? = nil
    }

    var label: String {
        switch self {
        case .slider(let s): s.label
        case .toggle(let l, _, _, _), .choice(let l, _, _, _, _), .matchSwitch(let l, _), .exposureOffset(let l),
             .action(let l, _, _), .stockLane(let l, _, _, _, _, _, _), .border(let l, _, _, _): l
        case .matchNote: "Camera brightness"
        case .colorFilters: "Color filter"
        }
    }

    /// The path it edits, or a name that stands for it.
    var key: String {
        switch self {
        case .slider(let s): s.path
        case .toggle(_, let p, _, _), .choice(_, let p, _, _, _), .colorFilters(let p): p
        case .stockLane(_, let p, let i, _, _, _, _): "\(p).\(i)"
        case .border(_, let f, let styles, _): "border.\(f).\(styles.map(\.rawValue).joined())"
        case .action(_, let a, _): a
        case .matchSwitch: "match"
        case .exposureOffset: "prep.exposure_ev"
        case .matchNote: "match-note"
        }
    }

    var advanced: Bool { if case .slider(let s) = self { s.advanced } else { false } }

    /// Shown while this path is true, or has `whenValue`.
    var condition: (path: String, value: String?)? {
        switch self {
        case .slider(let s): s.whenPath.map { ($0, s.whenValue) }
        case .toggle(_, _, let w, _): w.map { ($0, nil) }
        case .choice(_, _, _, let w, let v): w.map { ($0, v) }
        default: nil
        }
    }
}

struct ControlGroup: Hashable {
    let title: String
    let controls: [Control]
    /// The switch in its header.
    var enable: String? = nil
    /// How many of its first controls show without Advanced controls.
    var basic = Int.max
    var open = false
    var colorFilter = false
}

struct ControlSection: Hashable {
    let title: String
    let tab: String
    var controls: [Control] = []
    var groups: [ControlGroup] = []
    /// Skipped while scanning film directly.
    var print = false
    /// For camera RAWs only.
    var raw = false
    var footer: String? = nil
}

enum Controls {
    static let metering = ["average", "median", "center_weighted", "partial", "matrix", "multi_zone", "highlight_weighted"]
    static let rawWBModes = ["as_shot", "daylight", "tungsten", "custom"]
    private static let diffusionFilters = ["black_pro_mist", "glimmerglass", "pro_mist", "cinebloom"]

    /// macOS ColorFilter.effect, under the catalog's names.
    static let colorFilterEffects = [
        "none": "No glass in front of the lens.",
        "hoya_x1": "Lightens foliage; darkens red lips and skin a little, for a tanned look.",
        "hoya_x0": "Lightens foliage and darkens the sky a little. Kind to skin outdoors.",
        "hoya_y2": "Darkens blue sky a touch so clouds stand out. The everyday filter.",
        "hoya_ya3": "Darker sky, stronger clouds, less haze. Hides freckles and blemishes.",
        "hoya_r1": "Near-black blue sky, bright red and brick, pale skin and lips. Cuts haze hard.",
    ]

    private static func s(_ label: String, _ path: String, _ min: Double, _ max: Double, _ step: Double,
                          advanced: Bool = false, colorOnly: Bool = false, whenPath: String? = nil, whenValue: String? = nil) -> Control {
        .slider(.init(label: label, path: path, min: min, max: max, step: step, advanced: advanced, colorOnly: colorOnly,
                      whenPath: whenPath, whenValue: whenValue))
    }

    private static func curves(_ at: String) -> [Control] {
        [
            s("Gamma", "\(at).gamma_factor", 0.5, 2, 0.01),
            s("Fast gamma", "\(at).gamma_factor_fast", 0.5, 2, 0.01),
            s("Slow gamma", "\(at).gamma_factor_slow", 0.5, 2, 0.01),
            s("Red gamma", "\(at).gamma_factor_red", 0.5, 2, 0.01),
            s("Green gamma", "\(at).gamma_factor_green", 0.5, 2, 0.01),
            s("Blue gamma", "\(at).gamma_factor_blue", 0.5, 2, 0.01),
            s("Developer exhaustion", "\(at).developer_exhaustion", 0, 1, 0.01),
        ]
    }

    static let prep: [ControlSection] = [
        ControlSection(title: "RAW White Balance", tab: "Prep", controls: [
            .choice(label: "White balance", path: "io.raw_white_balance.mode", options: rawWBModes),
            s("Temperature (K)", "io.raw_white_balance.temperature", 1667, 25000, 1, whenPath: "io.raw_white_balance.mode", whenValue: "custom"),
            s("Tint", "io.raw_white_balance.tint", 0.01, 4, 0.01, whenPath: "io.raw_white_balance.mode", whenValue: "custom"),
        ], raw: true),
        ControlSection(title: "Brightness", tab: "Prep", controls: [
            .matchSwitch(label: "Match camera brightness",
                         help: "Develops the RAW about as bright as the camera’s own preview, and keeps it there when you change film, paper or a preset. Exposure adds to it."),
            .exposureOffset(label: "Exposure (EV)"),
            .matchNote,
            .toggle(label: "Auto exposure", path: "camera.auto_exposure",
                    help: "Meters the photograph and exposes the film so the metered area lands on mid-grey, as a camera's meter does. Exposure adds to it."),
            .choice(label: "Metering", path: "camera.auto_exposure_method", options: metering, whenPath: "camera.auto_exposure"),
        ]),
        ControlSection(title: "Tone", tab: "Prep", controls: [
            s("Highlights", "prep.highlights", -180, 100, 1),
            s("Shadows", "prep.shadows", -100, 100, 1),
            s("Contrast", "prep.contrast", -100, 100, 1),
            s("Lift", "prep.lift", -100, 100, 1),
            s("Gain", "prep.gain", -100, 100, 1),
        ]),
        ControlSection(title: "Color", tab: "Prep", controls: [
            s("Color Boost", "prep.color_boost", -100, 100, 1),
            s("Saturation", "prep.saturation", -100, 100, 1),
        ]),
        ControlSection(title: "Detail", tab: "Prep", controls: [
            s("Midtone Detail", "prep.midtone_detail", -100, 100, 1),
        ]),
    ]

    private static func diffusion(_ at: String, big: Bool) -> [Control] {
        let top = big ? 4.0 : 2.0
        let step = big ? 0.05 : 0.01
        return [
            .choice(label: "Filter", path: "\(at).filter_family", options: diffusionFilters),
            s("Strength", "\(at).strength", 0, 2, 0.01),
            s("Spatial scale", "\(at).spatial_scale", 0.1, 3, 0.01),
            s("Halo warmth", "\(at).halo_warmth", -1.5, 1.5, 0.01),
            s("Core intensity", "\(at).core_intensity", 0, top, step),
            s("Core size", "\(at).core_size", 0.1, 4, 0.05),
            s("Halo intensity", "\(at).halo_intensity", 0, top, step),
            s("Halo size", "\(at).halo_size", 0.1, big ? 4 : 3, big ? 0.05 : 0.01),
            s("Bloom intensity", "\(at).bloom_intensity", 0, top, step),
            s("Bloom size", "\(at).bloom_size", 0.1, big ? 4 : 3, big ? 0.05 : 0.01),
        ]
    }

    static let lab: [ControlSection] = [
        ControlSection(title: "Camera", tab: "Camera", controls: [
            s("Negative exposure (EV)", "camera.exposure_compensation_ev", -5, 5, 0.1),
            s("Film format (mm)", "camera.film_format_mm", 4, 120, 0.1),
            s("Lens blur (µm)", "camera.lens_blur_um", 0, 100, 0.1, advanced: true),
        ], groups: [
            ControlGroup(title: "Color Filter", controls: [.colorFilters(path: "camera.color_filter")], basic: 1, open: true, colorFilter: true),
            ControlGroup(title: "Lens Diffusion", controls: diffusion("camera.diffusion_filter", big: false),
                         enable: "camera.diffusion_filter.active", basic: 2),
        ]),
        ControlSection(title: "Film", tab: "Film", groups: [
            ControlGroup(title: "Film Curves", controls: curves("film_render.density_curves_morph"),
                         enable: "film_render.density_curves_morph.active", basic: 1),
            ControlGroup(title: "Grain", controls: [
                s("Amount", "film_render.grain.amount", 0, 2, 0.01),
                s("Luma grain", "film_render.grain.luma_grain", 0, 100, 1, colorOnly: true),
                s("Clump variation", "film_render.grain.clumping", 0, 100, 1),
                s("Clump range", "film_render.grain.clump_range", 1.5, 16, 0.1),
                s("Sparkle", "film_render.grain.sparkle", 0, 100, 1),
                s("Blur (px)", "film_render.grain.blur", 0, 3, 0.01),
                s("Sharpen amount", "film_render.grain.mult_usm_amount", 0, 3, 0.01),
                s("Sharpen radius (px)", "film_render.grain.mult_usm_sigma", 0, 3, 0.01),
                s("Dye clouds (µm)", "film_render.grain.blur_dye_clouds_um", 0, 5, 0.01),
                .stockLane(label: "Red granularity", path: "film_render.grain.rms_granularity", index: 0, min: 0, max: 80, step: 0.1, bw: "Granularity"),
                .stockLane(label: "Green granularity", path: "film_render.grain.rms_granularity", index: 1, min: 0, max: 80, step: 0.1, bw: nil),
                .stockLane(label: "Blue granularity", path: "film_render.grain.rms_granularity", index: 2, min: 0, max: 80, step: 0.1, bw: nil),
                .stockLane(label: "Red uniformity", path: "film_render.grain.uniformity", index: 0, min: 0, max: 1, step: 0.01, bw: "Uniformity"),
                .stockLane(label: "Green uniformity", path: "film_render.grain.uniformity", index: 1, min: 0, max: 1, step: 0.01, bw: nil),
                .stockLane(label: "Blue uniformity", path: "film_render.grain.uniformity", index: 2, min: 0, max: 1, step: 0.01, bw: nil),
                .stockLane(label: "Coarse grain size", path: "film_render.grain.particle_scale_sublayers", index: 0, min: 0.05, max: 2, step: 0.01, bw: "Coarse grain size"),
                .stockLane(label: "Medium grain size", path: "film_render.grain.particle_scale_sublayers", index: 1, min: 0.05, max: 2, step: 0.01, bw: "Medium grain size"),
                .stockLane(label: "Fine grain size", path: "film_render.grain.particle_scale_sublayers", index: 2, min: 0.05, max: 2, step: 0.01, bw: "Fine grain size"),
                s("Micro-clump blur (µm)", "film_render.grain.micro_structure.0", 0, 1, 0.01),
                s("Micro-clump size (nm)", "film_render.grain.micro_structure.1", 0, 100, 1),
            ], enable: "film_render.grain.active", basic: 3),
            ControlGroup(title: "Halation", controls: [
                s("Amount", "film_render.halation.halation_amount", 0, 3, 0.01),
                s("Spatial scale", "film_render.halation.halation_spatial_scale", 0.1, 5, 0.01),
                s("Scatter amount", "film_render.halation.scatter_amount", 0, 3, 0.01),
                s("Scatter scale", "film_render.halation.scatter_spatial_scale", 0.1, 5, 0.01),
                s("Bounces", "film_render.halation.halation_n_bounces", 1, 5, 1),
                s("Bounce decay", "film_render.halation.halation_bounce_decay", 0, 1, 0.01),
            ], enable: "film_render.halation.active", basic: 1),
            ControlGroup(title: "DIR Couplers", controls: [
                s("Amount", "film_render.dir_couplers.amount", 0, 2, 0.01),
                s("Diffusion (µm)", "film_render.dir_couplers.diffusion_size_um", 0, 100, 0.1),
                s("Tail (µm)", "film_render.dir_couplers.diffusion_tail_um", 0, 400, 1),
                s("Tail weight", "film_render.dir_couplers.diffusion_tail_weight", 0, 1, 0.01),
            ], enable: "film_render.dir_couplers.active", basic: 1),
            ControlGroup(title: "Film Base", controls: [
                s("Density", "film_render.base.scale", 0, 2, 0.01),
                s("Tilt", "film_render.base.tilt", -1, 1, 0.01),
                s("Cyan", "film_render.base.cyan", 0, 2, 0.01),
                s("Magenta", "film_render.base.magenta", 0, 2, 0.01),
                s("Yellow", "film_render.base.yellow", 0, 2, 0.01),
            ], enable: "film_render.base.active", basic: 1),
        ]),
        ControlSection(title: "Print", tab: "Print", groups: [
            ControlGroup(title: "Enlarger", controls: [
                s("Print exposure", "enlarger.print_exposure", 0.1, 5, 0.01),
                s("Magenta shift", "enlarger.m_filter_shift", -50, 50, 0.1),
                s("Yellow shift", "enlarger.y_filter_shift", -50, 50, 0.1),
                .action(label: "Balance Print", action: "balancePrint",
                        help: "Sets the magenta and yellow shifts so a mid-grey prints neutral with the current film, bases, paper and enlarger. Use it after changing the film base."),
                .toggle(label: "Exposure compensation", path: "enlarger.print_exposure_compensation"),
                s("Preflash exposure", "enlarger.preflash_exposure", 0, 0.5, 0.01),
                s("Preflash magenta", "enlarger.preflash_m_filter_shift", -50, 50, 0.1),
                s("Preflash yellow", "enlarger.preflash_y_filter_shift", -50, 50, 0.1),
            ], basic: 4, open: true),
            ControlGroup(title: "Print Diffusion", controls: diffusion("enlarger.diffusion_filter", big: true),
                         enable: "enlarger.diffusion_filter.active", basic: 2),
            ControlGroup(title: "Print Curves", controls: curves("print_render.density_curves_morph"),
                         enable: "print_render.density_curves_morph.active", basic: 1),
            ControlGroup(title: "Print Base", controls: [
                s("Density", "print_render.base.scale", 0, 2, 0.01),
                s("Cyan", "print_render.base.cyan", 0, 2, 0.01),
                s("Magenta", "print_render.base.magenta", 0, 2, 0.01),
                s("Yellow", "print_render.base.yellow", 0, 2, 0.01),
            ], enable: "print_render.base.active", basic: 1),
            ControlGroup(title: "Glare", controls: [
                s("Amount", "print_render.glare.percent", 0, 0.2, 0.001),
                s("Roughness", "print_render.glare.roughness", 0, 2, 0.01),
                s("Blur (px)", "print_render.glare.blur", 0, 5, 0.01),
            ], enable: "print_render.glare.active", basic: 1),
        ], print: true, footer: "Printing is skipped while scanning film directly."),
        ControlSection(title: "Scan & Color", tab: "Scan", groups: [
            ControlGroup(title: "Scanner", controls: [
                s("Lens blur (px)", "scanner.lens_blur", 0, 5, 0.01),
                s("Color noise reduction", "scanner.chroma_noise_reduction", 0, 100, 1),
                s("Unsharp radius (px)", "scanner.unsharp_mask.0", 0, 3, 0.01),
                s("Unsharp amount", "scanner.unsharp_mask.1", 0, 2, 0.01),
                .toggle(label: "White correction", path: "scanner.white_correction"),
                s("White level", "scanner.white_level", 0.5, 1, 0.01),
                .toggle(label: "Black correction", path: "scanner.black_correction"),
                s("Black level", "scanner.black_level", 0, 0.5, 0.01),
            ], basic: 0),
            ControlGroup(title: "Color Management", controls: [
                .choice(label: "Output gamut", path: "io.output_gamut_compress.algorithm", options: ["off", "oklch", "oklrab", "cam16ucs", "aces_rgc"]),
                .choice(label: "Input gamut", path: "io.input_gamut_compress.algorithm", options: ["off", "xy"]),
                .choice(label: "Spectral upsampling", path: "settings.rgb_to_raw_method", options: ["hanatos2025", "arctic2026beta04", "mallett2019", "athanor2027"]),
            ], basic: 0),
        ]),
    ]

    static let output: [ControlSection] = [
        ControlSection(title: "Vignette", tab: "Output", controls: [
            s("Amount", "vignette.amount", -100, 100, 1),
            s("Midpoint", "vignette.midpoint", 0, 100, 1),
            s("Roundness", "vignette.roundness", -100, 100, 1),
            s("Feather", "vignette.feather", 0, 100, 1),
        ]),
        ControlSection(title: "Border", tab: "Output", controls: [
            .border(label: "Add border", field: .enabled,
                    help: "Frames the photograph in a mat or a film frame. The preview always shows it; Include in export decides whether files get it."),
            .border(label: "Style", field: .style,
                    help: "Solid is a plain mat; Keyline adds a thin line around the photograph; Film is a scanned 120 film frame; 35mm a negative strip with the film’s edge print."),
            .border(label: "Width", field: .width, styles: [.solid, .keyline], help: "The mat’s width, in percent of the photograph’s long edge."),
            .border(label: "Line width", field: .line, styles: [.keyline], help: "The line’s width, in percent of the photograph’s long edge."),
            .border(label: "Color", field: .color, styles: [.solid, .keyline], help: "The mat’s colour."),
            .border(label: "Line color", field: .lineColor, styles: [.keyline], help: "The line’s colour."),
            .border(label: "Width", field: .filmWidth, styles: [.film], help: "Adds black around the film frame, in percent of the photograph’s long edge."),
            .border(label: "Extend to 3:4 for Instagram", field: .instagram,
                    help: "Adds white above and below, or at the sides, so Instagram shows the whole photograph in a 3:4 portrait post."),
            .border(label: "Include in export", field: .export, help: "Adds the border to exported photographs."),
        ]),
    ]

    static let all = prep + lab + output

    private static let titles = [
        "average": "Average", "median": "Median", "center_weighted": "Center-Weighted", "partial": "Partial",
        "matrix": "Matrix", "multi_zone": "Multi-Zone", "highlight_weighted": "Highlight-Weighted",
        "as_shot": "As Shot", "daylight": "Daylight", "tungsten": "Tungsten (2850 K)", "custom": "Custom",
        "black_pro_mist": "Black Pro-Mist", "glimmerglass": "Glimmerglass", "pro_mist": "Pro-Mist", "cinebloom": "CineBloom",
        "off": "Off", "oklch": "OKLCh", "oklrab": "OKLrab", "cam16ucs": "CAM16-UCS", "aces_rgc": "ACES RGC", "xy": "xy Chromaticity",
        "hanatos2025": "Hanatos 2025", "arctic2026beta04": "Arctic 2026 (Beta 04)", "mallett2019": "Mallett 2019", "athanor2027": "Athanor 2027",
    ]

    static func optionTitle(_ option: String) -> String {
        titles[option] ?? option.replacingOccurrences(of: "_", with: " ").capitalized
    }

    private static func decimals(_ step: Double) -> Int { max(0, Int(ceil(-log10(step) - 1e-9))) }

    /// A slider's value, snapped to its step and range as desktop stores it.
    static func snap(_ value: Double, min lo: Double, max hi: Double, step: Double) -> Double {
        let clamped = Swift.min(Swift.max(value, lo), hi)
        let steps = ((clamped - lo) / step).rounded()
        let scale = pow(10, Double(Swift.max(0, Int(floor(-log10(step))) + 1)))
        return Swift.min(((lo + steps * step) * scale).rounded() / scale, hi)
    }

    /// As desktop shows a value: up to the step's decimals, no trailing zeros.
    static func format(_ value: Double, step: Double) -> String {
        var text = String(format: "%.\(decimals(step))f", value)
        if text.contains(".") {
            while text.hasSuffix("0") { text.removeLast() }
            if text.hasSuffix(".") { text.removeLast() }
        }
        return text == "-0" ? "0" : text
    }
}
