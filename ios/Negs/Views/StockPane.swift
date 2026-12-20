import SwiftUI

/// Films and papers as tiles that preview the photograph through each
/// (Android Inspector.kt stockItems): favourites first, then by kind.
struct StockPane: View {
    @Bindable var editor: Editor
    @State private var papers = false
    @Environment(\.displayScale) private var displayScale

    private let columns = [GridItem(.adaptive(minimum: 104), spacing: 10)]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Picker("Stock", selection: $papers) {
                    Text("Film").tag(false)
                    Text("Paper").tag(true)
                }
                .pickerStyle(.segmented)

                TextField("Search", text: $editor.stockQuery)
                    .textFieldStyle(.roundedBorder)
                    .autocorrectionDisabled()

                if papers && editor.scanFilm {
                    Text("Printing is skipped while scanning film directly.").font(.footnote).foregroundStyle(.secondary)
                }
                options

                ForEach(groups, id: \.title) { group in
                    let (title, stocks) = (group.title, group.stocks)
                    Text(tr(title)).font(.footnote.weight(.semibold)).foregroundStyle(.secondary).textCase(.uppercase)
                    LazyVGrid(columns: columns, spacing: 10) {
                        ForEach(stocks) { stock in tile(stock) }
                    }
                }
            }
            .padding(.horizontal)
            .padding(.bottom, 24)
        }
    }

    private struct StockGroup { let title: String; let stocks: [Stock] }

    private var groups: [StockGroup] {
        guard let catalog = editor.catalog else { return [] }
        let query = editor.stockQuery.trimmingCharacters(in: .whitespaces).lowercased()
        let all = papers ? catalog.paperGroups(current: editor.edit.paper, negsBuilt: editor.showNegsBuilt)
            : catalog.filmGroups(current: editor.edit.film, fotufilm: editor.fotufilmFilms, negsBuilt: editor.showNegsBuilt)
        let filtered = all.map { ($0.0, $0.1.filter { query.isEmpty || $0.name.lowercased().contains(query) }) }.filter { !$0.1.isEmpty }
        let favorites = filtered.flatMap(\.1).filter(editor.isFavorite)
        return (favorites.isEmpty || !query.isEmpty ? [] : [StockGroup(title: "Favorites", stocks: favorites)])
            + filtered.map { StockGroup(title: $0.0, stocks: $0.1) }
    }

    @ViewBuilder
    private var options: some View {
        let stock = papers ? editor.currentPaper : editor.currentFilm
        let path = papers ? "print_render.development_time" : "film_render.development_time"
        if let stock, !stock.developmentTimes.isEmpty {
            Picker("Development time", selection: Binding(get: { editor.get(path)?.number }, set: {
                if papers { editor.setPaperDevelopmentTime($0) } else { editor.setFilmDevelopmentTime($0) }
            })) {
                Text("Standard").tag(Double?.none)
                ForEach(stock.developmentTimes, id: \.self) { t in Text(tr("{n} min", ["n": Controls.format(t, step: 0.1)])).tag(Double?.some(t)) }
            }
        }
        if !papers, editor.advanced || editor.isModified("io.scan_film") || editor.currentFilm?.positive == true {
            Toggle("Scan film directly", isOn: Binding(get: { editor.scanFilm }, set: { editor.setScanFilm($0) }))
        }
    }

    private func tile(_ stock: Stock) -> some View {
        let selected = stock.id == (stock.paper ? editor.edit.paper : editor.edit.film)
        let thumb = editor.thumbnails[stock.id]
        return Button {
            if stock.paper { editor.choosePaper(stock.id) } else { editor.chooseFilm(stock.id) }
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                Color.secondary.opacity(0.15)
                    .aspectRatio(1.3, contentMode: .fit)
                    .overlay {
                        if let thumb { Image(decorative: thumb.image, scale: 1).resizable().scaledToFill() }
                        else if editor.stockPreviews && editor.photo != nil { ProgressView() }
                    }
                    .clipped()
                .clipShape(RoundedRectangle(cornerRadius: 8))
                .overlay(RoundedRectangle(cornerRadius: 8).stroke(selected ? Color.accentColor : .clear, lineWidth: 3))
                .overlay(alignment: .topTrailing) {
                    if editor.isFavorite(stock) { Image(systemName: "star.fill").font(.caption2).foregroundStyle(.yellow).padding(5) }
                }
                Text(stock.name).font(.caption).lineLimit(2).multilineTextAlignment(.leading)
                    .foregroundStyle(selected ? Color.accentColor : Color.primary)
            }
        }
        .buttonStyle(.plain)
        .contextMenu {
            Button(editor.isFavorite(stock) ? "Remove from Favorites" : "Add to Favorites",
                   systemImage: editor.isFavorite(stock) ? "star.slash" : "star") { editor.toggleFavorite(stock) }
        }
        .task(id: editor.tileKey(stock)) {
            editor.wantThumbnail(stock, longSide: Int(150 * displayScale))
        }
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
