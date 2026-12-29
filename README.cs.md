# Negs

[English](README.md) · **Čeština** · [简体中文](README.zh-CN.md)

[![Downloads](https://img.shields.io/github/downloads/noahhaasis/negs/total)](https://github.com/noahhaasis/negs/releases)

**Vaše fotografie vyvolané na film.**

Negs je **svobodná** fotografická aplikace pro prohlížeč, Mac, Windows, Linux a Android, která vaše snímky prožene **fyzikální simulací filmu**: barvivy, fotopapírem, zářením kolem světel i zrnem. Výsledek vypadá jako skutečně vyfocený na film, ne jako pouhý filtr.

Negs staví na dvou open-source projektech: [spektrafilm](https://github.com/andreavolpato/spektrafilm) od Andrea Volpata (spektrální model filmu za každou emulzí) a [spektrafilm-rs](https://github.com/turbasvin/spektrafilm-rs) od turbasvina (Rust port běžící na GPU). Negs oba vylepšuje: GPU jádro dnes přesně odpovídá 64bitovému referenčnímu vykreslování, takže export běží na GPU a je několikanásobně rychlejší. Přidává také podporu Apple RAW, labové rámečky a nativní aplikace pro macOS, Windows, Linux a Android.

> [!TIP]
> **Simulace filmu, která drží krok s vámi.** Každý posuvník mění náhled v reálném čase. Rychlejší než spektrafilm-rs; dramaticky rychlejší než Python spektrafilm.

**[▶ Vyzkoušet v prohlížeči](https://getnegs.com/try/)** · bez instalace · fotografie zůstávají ve vašem zařízení

**[Stáhnout pro Mac](https://github.com/noahhaasis/negs/releases/download/v0.22.1/Negs-0.22.1-macos-universal.dmg)** · macOS 14 a novější · Apple Silicon i Intel · [instalace](#macos)

**[Stáhnout pro Windows](https://github.com/noahhaasis/negs/releases/download/v0.22.1/Negs-0.22.1-windows-x64-Setup.exe)** · Windows x64 ([přenosná verze](https://github.com/noahhaasis/negs/releases/download/v0.22.1/Negs-0.22.1-windows-x64-portable.zip)) · ARM64 ([instalátor](https://github.com/noahhaasis/negs/releases/download/v0.22.1/Negs-0.22.1-windows-arm64-Setup.exe), [přenosná verze](https://github.com/noahhaasis/negs/releases/download/v0.22.1/Negs-0.22.1-windows-arm64-portable.zip)) · [instalace](#windows)

**Linux** · x86_64 · [Flatpak](https://github.com/noahhaasis/negs/releases/download/v0.22.1/negs-0.22.1-linux-x86_64.flatpak) · [AppImage](https://github.com/noahhaasis/negs/releases/download/v0.22.1/Negs-0.22.1-x86_64.AppImage) · [Arch a Omarchy](#arch-a-omarchy) · [instalace](#linux)

**[Stáhnout pro Android](https://github.com/noahhaasis/negs/releases/download/v0.22.1/Negs-0.22.1-android-arm64.apk)** · Android 10 a novější (arm64-v8a, Vulkan 1.1) · [instalace](#android)

[getnegs.com](https://getnegs.com)

| RAW · výchozí převod Apple | Negs · Kodak Ektar 100 |
|---|---|
| ![Řím za soumraku, RAW vykreslený výchozím převodem macOS](docs/readme/compare-before.webp) | ![Tatáž fotografie vyvolaná na Ektar 100 v aplikaci Negs](docs/readme/compare-after.webp) |

## Temná komora v okně

![Okno Negs: letecký snímek surfařů na pláži v rámečku Kodak Ektar 100, vpravo ovládání filmu, fotoaparátu a zvětšeniny](docs/readme/app-window.webp)

V prohlížeči, na mobilu i jako nativní aplikace pro Mac, Windows a Linux. Vyberte film, papír, pohněte posuvníkem a sledujte změnu živě.

**Otevírání a organizace**
- Otevírá soubory RAW z většiny fotoaparátů (včetně Nikon HE a HE★ a 60MP středoformátu), JPEG, TIFF a PNG se zachováním barevných profilů.
- **Galerie (Mac, Windows a Linux):** otevřete složku a máte knihovnu bez jakéhokoli importu. Procházejte v mřížce nebo na filmovém pásu, hodnoťte hvězdičkami, označujte příznaky, filtrujte a prohlížejte si rovnou vyvolané snímky.
- Hromadný export výběru, hodnocení nebo filtru na jeden klik.

**Vyvolání**
- Více než 70 filmů a fotopapírů s náhledem přímo na vaší fotografii.
- **Příprava:** světla, stíny, kontrast, černá a bílá, živost i sytost barev, kresba ve středních tónech a *Přizpůsobit jasu fotoaparátu*.
- **Korekce objektivu** na Macu, Windows a Linuxu: zkreslení, vinětace a barevná vada podle metadat fotoaparátu.
- Vyvážení bílé u RAW: podle snímku, denní světlo, žárovkové nebo vlastní teplota a nádech.
- *Velikost obrazu* mění rozměry snímku ještě před simulací filmu, takže zrno a halace vznikají ve správné velikosti pro tisk.
- Ořez, narovnání a rámečky se skutečným okrajovým potiskem jednotlivých filmů.
- Předvolby filmů a Temné komory (včetně komunitních předvoleb spektrafilm).
- **Lokalizace:** kompletní rozhraní v **angličtině**, **češtině (Čeština)** a na webu i Androidu také v **čínštině (简体中文)**.

**Export**
- PNG, TIFF nebo JPEG (s nastavením kvality), se zachováním EXIF, v 8 nebo 16 bitech na kanál a v barevných prostorech sRGB, Display P3, Adobe RGB nebo ProPhoto RGB (16 bitů) s vloženým ICC profilem.
- Rychlý export na GPU i 64bitový referenční export na CPU.
- Export aktuálního filmu a papíru jako 33³ `.cube` LUT (`Soubor → Exportovat LUT…`).

## Chemie, ne filtr

Negs nehádá, jak film vypadá. Sleduje cestu světla celým řetězcem (film, zvětšovák, papír, skener) podle změřených dat jednotlivých emulzí.

- **Barvy ze spektra:** fotografie se převede zpět na světlo, exponuje na tři vrstvy barviv filmu, zvětší na papír a naskenuje.
- **Halace:** jasná světla vytvářejí typickou červenou záři odrazem od podložky filmu.
- **Zrno přímo v obraze:** zrno se simuluje v každé vrstvě podle místní hustoty filmu.
- **Ostrost vývojky:** chemie vyvolávání zvýrazňuje hrany a prohlubuje barvy na přechodech tónů.
- **Záleží i na papíru:** fotopapír mění charakter výsledku stejně výrazně jako samotný film.

## Instalace

### V prohlížeči (včetně iPhone a iPad)

Bez instalace: otevřete **[getnegs.com/try](https://getnegs.com/try/)** v jakémkoli moderním prohlížeči. Aplikace běží kompletně lokálně ve vašem zařízení (přes WebGPU, kde je dostupné), takže fotografie se nikam nenahrávají. Pro iOS/iPadOS je to oficiální způsob používání Negs (podporuje přidání na plochu jako PWA včetně češtiny).

### macOS

1. **Stáhněte** `.dmg` z [vydaných verzí](https://github.com/noahhaasis/negs/releases).
2. **Přetáhněte** **Negs** do složky **Aplikace**.
3. **Spusťte jednou** a při prvním varování Gatekeeperu potvrďte v *Nastavení systému → Soukromí a zabezpečení → Přesto otevřít* (aplikace není podepsaná placeným certifikátem Apple).

### Windows

Nativní aplikace pro Windows x64 a ARM64 se stejným enginem jako na Macu (včetně českého instalátoru i rozhraní).

1. Stáhněte [`Negs-0.22.1-windows-x64-Setup.exe`](https://github.com/noahhaasis/negs/releases/download/v0.22.1/Negs-0.22.1-windows-x64-Setup.exe) (nebo ARM64 / přenosnou `.zip` verzi).
2. Při varování SmartScreen zvolte *Další informace → Přesto spustit*.

### Linux

Dostupné pro `x86_64` jako **Flatpak**, **AppImage** i balíček pro **Arch / Omarchy** (vyžaduje ovladač Vulkan):

```sh
flatpak install --user negs-0.22.1-linux-x86_64.flatpak
```

```sh
chmod +x Negs-0.22.1-x86_64.AppImage
./Negs-0.22.1-x86_64.AppImage
```

```sh
curl -fsSL https://raw.githubusercontent.com/noahhaasis/negs/main/linux/get-negs.sh | sh
```

### Android

Nativní aplikace pro Android 10+ (`arm64-v8a`, Vulkan 1.1) — stáhněte [`Negs-0.22.1-android-arm64.apk`](https://github.com/noahhaasis/negs/releases/download/v0.22.1/Negs-0.22.1-android-arm64.apk) a nainstalujte.

## Užitečné zkratky

| | Mac | Windows a Linux |
|---|---|---|
| Otevřít složku | ⌘O | Ctrl+O |
| Otevřít fotografii | ⌘O | Ctrl+Alt+O |
| Exportovat | ⇧⌘E | Ctrl+Shift+E |
| Uložit náhled | ⌘S | Ctrl+S |
| Otočit | ⌘R | Ctrl+R |
| Přizpůsobit / 100 % | ⌘0 / ⌘1 | Ctrl+0 / Ctrl+1 |
| Zobrazit/skrýt úpravy | ⌥⌘I | F7 |
| Podržet originál | \ | O nebo \ |

## Licence

Negs je svobodný software pod licencí **GNU General Public License v3** ([plné znění](LICENSE)). Třetí strany (spektrafilm, Fotufilm, rawler, LibRaw, Sparkle, Newsreader) si ponechávají své vlastní licence — podrobnosti najdete v [anglickém README](README.md#credits).
