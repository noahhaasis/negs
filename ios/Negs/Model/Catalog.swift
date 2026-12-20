import Foundation

/// A film or paper, as the engine's `catalog` lists it.
struct Stock: Identifiable, Hashable {
    let id: String
    let name: String
    let paper: Bool
    let bw: Bool
    let positive: Bool
    let cinePrint: Bool
    let targetPrint: String?
    let fotufilm: Bool
    let manufacturerData: Bool
    let negsBuilt: Bool
    /// The film's grain presets, by field (`rms_granularity`…), per layer.
    let grain: [String: [Double]]
    let developmentTimes: [Double]
}

struct ColorFilterGlass: Hashable {
    let key: String
    let name: String
    let glass: String
    /// 0xRRGGBB.
    let colour: Int
}

/// The engine's catalog: the stocks, the default params every edit starts
/// from, and the glasses for black-and-white film (Android Catalog.kt).
struct Catalog {
    let stocks: [Stock]
    let defaults: JSON
    let colorFilters: [ColorFilterGlass]
    /// What a preset leaves as it is (presets::KEPT).
    let presetKept: [String]

    func stock(_ id: String) -> Stock? { stocks.first { $0.id == id } }
    var films: [Stock] { stocks.filter { !$0.paper } }
    var papers: [Stock] { stocks.filter(\.paper) }

    private func isMotionPicturePrint(_ p: Stock) -> Bool {
        p.paper && (p.cinePrint || p.name.contains("Vision") || p.name.contains("Print Film"))
    }

    /// Films as web/app.js `filmGroups` groups them, without those Settings
    /// hides. The film in use stays listed.
    func filmGroups(current: String, fotufilm: String, negsBuilt: Bool) -> [(String, [Stock])] {
        let cinemaPrints = Set(papers.filter(isMotionPicturePrint).map(\.id))
        func lists(_ s: Stock) -> Bool {
            (!s.fotufilm || fotufilm == "all" || (fotufilm == "datasheets" && s.manufacturerData)) && (negsBuilt || !s.negsBuilt)
        }
        let listed = films.filter { lists($0) || $0.id == current }
        func kind(_ s: Stock) -> String {
            if s.bw { return "Black & White" }
            if s.positive { return "Color Slide" }
            if let t = s.targetPrint, cinemaPrints.contains(t) { return "Motion Picture" }
            return "Color Negative"
        }
        return ["Color Negative", "Color Slide", "Motion Picture", "Black & White"]
            .map { title in (title, listed.filter { kind($0) == title }) }
            .filter { !$0.1.isEmpty }
    }

    /// Papers as web/app.js `paperGroups`.
    func paperGroups(current: String, negsBuilt: Bool) -> [(String, [Stock])] {
        let listed = papers.filter { negsBuilt || !$0.negsBuilt || $0.id == current }
        func kind(_ s: Stock) -> String {
            if s.bw { return "Black & White" }
            if isMotionPicturePrint(s) { return "Motion Picture Print" }
            return "Color Paper"
        }
        return ["Color Paper", "Motion Picture Print", "Black & White"]
            .map { title in (title, listed.filter { kind($0) == title }) }
            .filter { !$0.1.isEmpty }
    }

    init(_ result: JSON) throws {
        guard case .array(let profiles)? = result["profiles"], let defaults = result["defaults"] else {
            throw Engine.Failure(message: "The engine's catalog has no profiles.")
        }
        stocks = profiles.compactMap { p in
            guard let id = p["id"]?.text else { return nil }
            return Stock(
                id: id,
                name: p["name"]?.text ?? id,
                paper: p["paper"]?.bool == true,
                bw: p["bw"]?.bool == true,
                positive: p["positive"]?.bool == true,
                cinePrint: p["cine_print"]?.bool == true,
                targetPrint: p["target_print"]?.text,
                fotufilm: p["fotufilm"]?.bool == true,
                manufacturerData: p["manufacturer_data"]?.bool != false,
                negsBuilt: p["negs_built"]?.bool == true,
                grain: (p["grain"]?.object ?? [:]).mapValues(\.numbers),
                developmentTimes: p["development_times"]?.numbers ?? []
            )
        }
        self.defaults = defaults
        if case .array(let filters)? = result["color_filters"] {
            colorFilters = filters.compactMap { f in
                guard let key = f["key"]?.text else { return nil }
                let hex = f["colour"]?.text.map { $0.replacingOccurrences(of: "#", with: "") }
                return ColorFilterGlass(key: key, name: f["name"]?.text ?? key, glass: f["glass"]?.text ?? "",
                                        colour: hex.flatMap { Int($0, radix: 16) } ?? 0x808080)
            }
        } else {
            colorFilters = []
        }
        if case .array(let kept)? = result["preset_kept"] { presetKept = kept.compactMap(\.text) } else { presetKept = [] }
    }
}
