import Foundation

/// `text` in the interface language, with `{name}` holes filled from
/// `params` either way: tr("Saved “{name}”", ["name": file.name]).
///
/// The keys are the English, as on the web and Android (web/i18n.mjs,
/// Android I18n.kt). The translations are zh-Hans.lproj/Localizable.strings,
/// which ios/sync-strings.py makes from the web's dictionary, Android's and
/// iOS's own; SwiftUI's literal labels read the same table. The language is
/// the phone's, or the one picked for Negs in Settings.
func tr(_ text: String, _ params: [String: Any] = [:]) -> String {
    var s = Bundle.main.localizedString(forKey: text, value: text, table: nil)
    for (name, value) in params { s = s.replacingOccurrences(of: "{\(name)}", with: "\(value)") }
    return s
}
