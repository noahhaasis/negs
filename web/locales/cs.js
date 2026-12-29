// The Czech interface strings. Keys are the English sources
// (web/i18n.mjs's tr() looks them up, showing the English when one is
// missing); web/checks/i18n.test.mjs checks that every key is still in the
// sources, that every shown string has a key, and that {name} placeholders
// match one for one.
window.NEGS_I18N.dict = {

  // ---- Stránka a prázdný stav (index.html) -----------------------------------

  "Negs — spektrafilm web app: free online film simulation": "Negs — webová aplikace spektrafilm: bezplatná online simulace filmu",
  "Back to the Negs website": "Zpět na web Negs",
  "Drop to open": "Přetáhněte pro otevření",
  "Your photo, through film": "Vaše fotka přes film",
  "Negs simulates exposing film, developing it, and making a print. This quick tour shows how each stage shapes your photo. You can skip it or leave at any time.":
    "Negs simuluje expozici filmu, jeho vyvolání i zvětšení na fotopapír. Tento krátký průvodce vám ukáže, jak jednotlivé fáze utvářejí výsledek. Můžete ho kdykoli přeskočit nebo ukončit.",
  "Start tutorial": "Spustit průvodce",
  "Not now": "Teď ne",
  "Open a photograph": "Otevřít fotografii",
  "A camera RAW, JPEG, PNG or TIFF. Drop it here, or choose one.": "RAW z fotoaparátu, JPEG, PNG nebo TIFF. Přetáhněte ho sem nebo vyberte ze zařízení.",
  "Your photo stays in your browser.": "Vaše fotografie zůstává pouze v prohlížeči.",
  "Choose photo…": "Vybrat fotografii…",
  "Try a sample photo": "Vyzkoušet ukázkovou fotku",

  // ---- Hlavní tlačítka a nástroje --------------------------------------------

  "Open…": "Otevřít…",
  "Export": "Export",
  "More": "Další",
  "Presets and LUT": "Předvolby a LUT",
  "Import preset…": "Importovat předvolbu…",
  "Export preset…": "Exportovat předvolbu…",
  "Export LUT…": "Exportovat LUT…",
  "A 33 × 33 × 33 CUBE file, sRGB in and out, with the current film and paper color settings. Excludes auto exposure, print filter shifts, preflash, grain, halation, glare, diffusion, blur, sharpening, RAW development and Post edits.":
    "Soubor CUBE 33 × 33 × 33 (sRGB na vstupu i výstupu) s aktuálním barevným nastavením filmu a papíru. Nezahrnuje automatickou expozici, korekci filtrace zvětšováku, předosvit, zrno, halaci, odlesk, difuzi, rozostření, doostření, vyvolání RAW ani úpravy po skenování.",
  "Cancel": "Zrušit",
  "Done": "Hotovo",
  "Crop": "Ořez",
  "Crop and straighten (C or ⌘/Ctrl+K)": "Ořez a narovnání (C nebo ⌘/Ctrl+K)",
  "Rotate counterclockwise": "Otočit proti směru hodinových ručiček",
  "Rotate clockwise": "Otočit po směru hodinových ručiček",
  "Turn left (Shift+R)": "Otočit doleva (Shift+R)",
  "Turn right (R)": "Otočit doprava (R)",
  "Show Original": "Zobrazit originál",
  "Hold to show the original (\\)": "Podržením zobrazíte originál (\\)",
  "Tap to show the original; tap again to go back": "Klepnutím zobrazíte originál; dalším klepnutím se vrátíte",
  "Fit": "Přizpůsobit",
  "Fit the photograph in the view (double-click)": "Přizpůsobit fotografii zobrazení (dvojklik)",
  "Actual size: a pixel of the photograph on each screen pixel (double-click)": "Skutečná velikost: 1 pixel fotografie na 1 pixel obrazovky (dvojklik)",
  "Drag crop corners or edges to resize; drag inside to move": "Táhněte za rohy nebo okraje pro změnu velikosti; uvnitř pro posunutí",
  "Next sample →": "Další ukázka →",
  "Sample photo": "Ukázková fotografie",
  "Sample photos": "Ukázkové fotografie",
  "Only Sample 1 is available offline once saved.": "Po uložení je offline dostupná pouze Ukázka 1.",
  "Credits & source": "Autoři a zdrojový kód",

  // ---- Postranní panel: filmy a papíry ---------------------------------------

  "Prep": "Příprava",
  "Lab": "Temná komora",
  "Output": "Výstup",
  "Scan": "Sken",
  "Stock": "Materiál",
  "Inspector": "Inspektor",
  "Film": "Film",
  "Development": "Vyvolání",
  "Print development": "Vyvolání papíru",
  "Scan film directly": "Skenovat film přímo",
  "Skip printing and scan the developed film, as for slides.": "Přeskočit zvětšování na papír a naskenovat přímo vyvolaný film, jako u diapozitivů.",
  "Paper": "Papír",
  "Profile default": "Výchozí profil",
  "{n} min": "{n} min",
  "Favorites": "Oblíbené",
  "Search films": "Hledat filmy",
  "No {what} match “{query}”": "Dotazu „{query}“ neodpovídají žádné {what}",
  "films": "filmy",
  "papers": "papíry",
  "Add to favorites": "Přidat do oblíbených",
  "Remove from favorites": "Odebrat z oblíbených",
  "Add {name} to favorites": "Přidat {name} do oblíbených",
  "Remove {name} from favorites": "Odebrat {name} z oblíbených",
  "Color Negative": "Barevný negativ",
  "Color Slide": "Barevný diapozitiv",
  "Motion Picture": "Kino film",
  "Color Paper": "Barevný papír",
  "Motion Picture Print": "Pozitivní kinopapír",
  "Black & White": "Černobílý",

  // ---- Příprava (Prep) -------------------------------------------------------

  "RAW White Balance": "Vyvážení bílé RAW",
  "White balance": "Vyvážení bílé",
  "Temperature (K)": "Teplota chromatičnosti (K)",
  "Tint": "Odstín",
  "Brightness": "Jas",
  "Match camera brightness": "Přizpůsobit jasu fotoaparátu",
  "Match original brightness": "Přizpůsobit jasu originálu",
  "Develops the RAW about as bright as the camera’s own preview, and keeps it there when you change film, paper or a preset. Exposure adds to it.":
    "Vyvolá RAW přibližně stejně jasně jako náhled z fotoaparátu a udrží stejný jas i při změně filmu, papíru nebo předvolby. Expozice se k této hodnotě přičítá.",
  "Develops the photograph about as bright as the file itself, and keeps it there when you change film, paper or a preset. Exposure adds to it.":
    "Vyvolá fotografii přibližně stejně jasně jako původní soubor a udrží stejný jas i při změně filmu, papíru nebo předvolby. Expozice se k této hodnotě přičítá.",
  "Exposure (EV)": "Expozice (EV)",
  "Camera brightness": "Jas fotoaparátu",
  "Auto exposure": "Automatická expozice",
  "Metering": "Měření expozice",
  "Tone": "Tóny",
  "Highlights": "Světla",
  "Shadows": "Stíny",
  "Contrast": "Kontrast",
  "Lift": "Projasnění černé",
  "Gain": "Zisk",
  "Color": "Barva",
  "Color Boost": "Zvýraznění barev",
  "Saturation": "Sytost",
  "Detail": "Detail",
  "Midtone Detail": "Detail středních tónů",

  // ---- Temná komora (Lab): fotoaparát a film ---------------------------------

  "Camera": "Fotoaparát",
  "Negative exposure (EV)": "Expozice negativu (EV)",
  "Film format (mm)": "Formát filmu (mm)",
  "Lens blur (µm)": "Rozostření objektivu (µm)",
  "Color Filter": "Barevný filtr",
  "Color filter": "Barevný filtr",
  "Green": "Zelený",
  "Yellow-green": "Žlutozelený",
  "Orange": "Oranžový",
  "Red": "Červený",
  "Lens Diffusion": "Difuzní filtr objektivu",
  "Filter": "Filtr",
  "Strength": "Síla",
  "Spatial scale": "Prostorové měřítko",
  "Halo warmth": "Teplota záře",
  "Core intensity": "Intenzita jádra",
  "Core size": "Velikost jádra",
  "Halo intensity": "Intenzita záře",
  "Halo size": "Velikost záře",
  "Bloom intensity": "Intenzita rozptylu",
  "Bloom size": "Velikost rozptylu",
  "Film Curves": "Křivky filmu",
  "Gamma": "Gama",
  "Fast gamma": "Gama rychlé vrstvy",
  "Slow gamma": "Gama pomalé vrstvy",
  "Red gamma": "Červená gama",
  "Green gamma": "Zelená gama",
  "Blue gamma": "Modrá gama",
  "Developer exhaustion": "Vyčerpání vývojky",
  "Grain": "Zrno",
  "Red granularity": "Zrnitost červené vrstvy",
  "Green granularity": "Zrnitost zelené vrstvy",
  "Blue granularity": "Zrnitost modré vrstvy",
  "Granularity": "Zrnitost",
  "Red uniformity": "Rovnoměrnost červené vrstvy",
  "Green uniformity": "Rovnoměrnost zelené vrstvy",
  "Blue uniformity": "Rovnoměrnost modré vrstvy",
  "Uniformity": "Rovnoměrnost",
  "Coarse grain size": "Velikost hrubého zrna",
  "Medium grain size": "Velikost středního zrna",
  "Fine grain size": "Velikost jemného zrna",
  "Dye clouds (µm)": "Barvivová oblaka (µm)",
  "Blur (px)": "Rozostření (px)",
  "Sharpen amount": "Síla doostření",
  "Sharpen radius (px)": "Poloměr doostření (px)",
  "Luma grain": "Jasové zrno",
  "Clump variation": "Shlukování zrna",
  "Clump range": "Dosah shluků",
  "Sparkle": "Jiskření zrna",
  "Micro-clump blur (µm)": "Rozostření mikroshluků (µm)",
  "Micro-clump size (nm)": "Velikost mikroshluků (nm)",
  "Halation": "Halace",
  "Amount": "Množství",
  "Scatter amount": "Síla rozptylu",
  "Scatter scale": "Rozsah rozptylu",
  "Bounces": "Počet odrazů",
  "Bounce decay": "Útlum odrazů",
  "DIR Couplers": "DIR vazebné složky",
  "Diffusion (µm)": "Difuze (µm)",
  "Tail (µm)": "Dosah ocasu (µm)",
  "Tail weight": "Váha ocasu",
  "Film Base": "Podložka filmu",
  "Density": "Hustota",
  "Tilt": "Sklon",
  "Cyan": "Azurová",
  "Magenta": "Purpurová",
  "Yellow": "Žlutá",

  // ---- Temná komora (Lab): zvětšování a skenování ----------------------------

  "Print": "Zvětšenina",
  "Printing is skipped while scanning film directly.": "Při přímém skenování filmu se zvětšování na papír přeskakuje.",
  "Enlarger": "Zvětšovák",
  "Print exposure": "Expozice papíru",
  "Magenta shift": "Purpurová korekce",
  "Yellow shift": "Žlutá korekce",
  "Balance Print": "Vyvážit zvětšeninu",
  "Balancing…": "Vyvažuji…",
  "Sets the magenta and yellow shifts so a mid-grey prints neutral with the current film, bases, paper and enlarger. Use it after changing the film base.":
    "Nastaví purpurovou a žlutou korekci tak, aby střední šedá vyšla na aktuálním filmu, podložce, papíru a zvětšováku neutrálně. Použijte po změně podložky filmu.",
  "Exposure compensation": "Kompenzace expozice",
  "Preflash exposure": "Expozice předosvitu",
  "Preflash magenta": "Purpurová pro předosvit",
  "Preflash yellow": "Žlutá pro předosvit",
  "Print Diffusion": "Difuzní filtr zvětšováku",
  "Print Curves": "Křivky papíru",
  "Print Base": "Podložka papíru",
  "Glare": "Odlesk",
  "Roughness": "Drsnost",
  "Scan & Color": "Sken a barvy",
  "Scanner": "Skener",
  "Lens blur (px)": "Rozostření objektivu (px)",
  "Color noise reduction": "Redukce barevného šumu",
  "Unsharp radius (px)": "Poloměr doostření (px)",
  "Unsharp amount": "Síla doostření",
  "White correction": "Korekce bílého bodu",
  "White level": "Úroveň bílé",
  "Black correction": "Korekce černého bodu",
  "Black level": "Úroveň černé",
  "Color Management": "Správa barev",
  "Output gamut": "Výstupní gamut",
  "Input gamut": "Vstupní gamut",
  "Spectral upsampling": "Spektrální převod",
  "Off": "Vypnuto",
  "As Shot": "Dle snímku",
  "Daylight": "Denní světlo",
  "Tungsten (2850 K)": "Žárovka (2850 K)",
  "Custom": "Vlastní",
  "Average": "Průměrové",
  "Median": "Mediánové",
  "Center-Weighted": "Se zdůrazněným středem",
  "Partial": "Částečné",
  "Matrix": "Maticové",
  "Multi-Zone": "Vícezónové",
  "Highlight-Weighted": "Se zdůrazněnými světly",
  "xy Chromaticity": "Chromatičnost xy",

  // ---- Výstup (Output): vinětace a rámeček -----------------------------------

  "Vignette": "Vinětace",
  "Midpoint": "Střed",
  "Roundness": "Kulatost",
  "Feather": "Prolnutí",
  "Border": "Rámeček",
  "Add border": "Přidat rámeček",
  "Style": "Styl",
  "Solid": "Plný",
  "Keyline": "Tenká linka",
  "Width": "Šířka",
  "Line width": "Tloušťka linky",
  "Color": "Barva",
  "Line color": "Barva linky",
  "Extend to 3:4 for Instagram": "Rozšířit na 3:4 pro Instagram",
  "Include in export": "Zahrnout do exportu",

  // ---- Ořez ------------------------------------------------------------------

  "Aspect Ratio": "Poměr stran",
  "Crop aspect ratio": "Poměr stran ořezu",
  "Height": "Výška",
  "Drag to resize, or tap": "Tažením změňte velikost nebo klepněte",
  "Original": "Originál",
  "Freeform": "Volný",
  "Square · 6×6": "Čtverec · 6×6",
  "Custom ratio width": "Vlastní šířka poměru",
  "Custom ratio height": "Vlastní výška poměru",
  "Crop orientation": "Orientace ořezu",
  "Landscape": "Na šířku",
  "Portrait": "Na výšku",
  "Straighten": "Narovnání",
  "Level a crooked horizon. The crop shrinks to stay on the photograph.": "Srovná nakřivený horizont. Ořez se zmenší, aby zůstal uvnitř fotografie.",
  "Reset angle": "Resetovat úhel",
  "Straightening angle in degrees": "Úhel narovnání ve stupních",
  "Straighten photograph": "Narovnat fotografii",
  "Drag to level the horizon; double-click to reset": "Tažením srovnáte horizont; dvojklikem resetujete",
  "Size": "Velikost",
  "Reset Crop": "Resetovat ořez",
  "Drag corners or edges to resize, or drag inside to move. Drag the dial below the photograph to level it. Return applies; Escape cancels. Borders are added after cropping.":
    "Táhněte za rohy nebo hrany pro změnu velikosti, uvnitř pro posunutí. Horizont srovnáte tažením pravítka pod fotografií. Enter potvrdí, Escape zruší. Rámeček se přidává až po ořezu.",

  // ---- Nastavení -------------------------------------------------------------

  "Settings": "Nastavení",
  "Advanced controls": "Pokročilé ovládací prvky",
  "Show every camera, film, print and scan setting. Off, the Lab shows the ones most photos need, plus any that you or a preset changed.":
    "Zobrazí všechna nastavení fotoaparátu, filmu, papíru a skeneru. Při vypnutí ukazuje Temná komora jen ta nejdůležitější plus všechny parametry změněné vámi nebo předvolbou.",
  "Film and paper previews": "Náhledy filmů a papírů",
  "Show each film and paper on your photograph. They use about 100 MB, and turn off if Negs runs out of memory.":
    "Zobrazí každý film a papír přímo na vaší fotografii. Zabírají přibližně 100 MB a při nedostatku paměti se automaticky vypnou.",
  "Full-resolution export": "Export v plném rozlišení",
  "Export every pixel of the photograph. Slower and uses more memory on phones; turns off if Negs runs out of memory.":
    "Exportuje každý pixel fotografie. Na telefonech je pomalejší a náročnější na paměť; při nedostatku paměti se vypne.",
  "Fotufilm films": "Filmy Fotufilm",
  "All": "Všechny",
  "From datasheets": "Z technických listů",
  "None": "Žádné",
  "Films ported from Fotufilm. From datasheets hides the eight it models from sample photographs rather than the manufacturer’s data. Photos already using a hidden film keep it.":
    "Filmy převzaté z projektu Fotufilm. Volba „Z technických listů“ skryje osm filmů modelovaných podle ukázkových snímků namísto údajů výrobce. Fotografie, které skrytý film už používají, si ho ponechají.",
  "Show Negs-built films": "Zobrazit filmy sestavené v Negs",
  "Films Negs prepared itself from manufacturers’ datasheets, still being checked: the Eterna cine films; Pro 160S, 160C and 800Z, Superia 1600, True Definition 400 and Reala Ace; Kodak Portra 400NC, 400VC and EXR 100T; Agfa Portrait XPS 160 and Konica Minolta Professional 160; the Velvia 100F, Provia 400F and 400X, Sensia and 64T slides; and the Eterna-CP and Agfa Print CP30 print films. Photos already using one keep it.":
    "Filmy, které Negs připravil sám z technických listů výrobců a stále se ověřují: kinofilmy Eterna; Pro 160S, 160C a 800Z, Superia 1600, True Definition 400 a Reala Ace; Kodak Portra 400NC, 400VC a EXR 100T; Agfa Portrait XPS 160 a Konica Minolta Professional 160; diapozitivy Velvia 100F, Provia 400F a 400X, Sensia a 64T; a kopírovací filmy Eterna-CP a Agfa Print CP30. Fotografie, které je už používají, si je ponechají.",
  "Match new photographs to camera brightness": "Přizpůsobit nové fotky jasu fotoaparátu",
  "New RAWs match the camera preview; JPEG, PNG and TIFF match the original file.":
    "Nové soubory RAW odpovídají náhledu fotoaparátu; JPEG, PNG a TIFF odpovídají původnímu souboru.",
  "Engine": "Výpočetní jádro",
  "WebGPU uses the graphics chip and is much faster. CPU works without it.": "WebGPU využívá grafický čip a je výrazně rychlejší. CPU funguje i bez něj.",
  "Language": "Jazyk",
  "The interface language. Negs reloads to apply it.": "Jazyk rozhraní. Po změně se Negs znovu načte.",

  // ---- Předvolby a odkazy ----------------------------------------------------

  "Export preset": "Exportovat předvolbu",
  "Name": "Název",
  "Preset link": "Odkaz na předvolbu",
  "Copy link": "Kopírovat odkaz",
  "Close": "Zavřít",
  "Download preset": "Stáhnout předvolbu",
  "Shared preset": "Sdílená předvolba",
  "Try on a sample photo": "Vyzkoušet na ukázkové fotce",
  "No photograph is included in this link.": "Tento odkaz neobsahuje žádnou fotografii.",
  "Continue to the editor": "Pokračovat do editoru",
  "Enter a name.": "Zadejte název.",
  "Use at most {n} characters.": "Použijte nejvýše {n} znaků.",
  "A name can’t contain / \\ : * ? \" < > or |.": "Název nesmí obsahovat / \\ : * ? \" < > ani |.",
  "A name can’t start with a period.": "Název nesmí začínat tečkou.",
  "A name can’t start with a space or end with a space or period.": "Název nesmí začínat mezerou ani končit mezerou či tečkou.",
  "“{name}” is reserved on Windows.": "„{name}“ je ve Windows vyhrazený název.",
  "The preset in this link is too large.": "Předvolba v tomto odkazu je příliš velká.",
  "This preset link is damaged or incomplete.": "Tento odkaz na předvolbu je poškozený nebo neúplný.",
  "This browser can’t make preset links. Download the preset instead.": "Tento prohlížeč neumí vytvářet odkazy na předvolby. Místo toho předvolbu stáhněte.",
  "This preset is too large for a link. Download the preset to share it.": "Tato předvolba je pro odkaz příliš velká. Pro sdílení ji stáhněte jako soubor.",
  "This preset link is empty.": "Tento odkaz na předvolbu je prázdný.",
  "This preset link is too long.": "Tento odkaz na předvolbu je příliš dlouhý.",
  "This preset link is from a newer Negs. Reload to update, then open it again.": "Tento odkaz pochází z novější verze Negs. Obnovte stránku pro aktualizaci a otevřete ho znovu.",
  "This browser can’t open preset links.": "Tento prohlížeč neumí otevírat odkazy na předvolby.",
  "Applied “{name}”.": "Použita předvolba „{name}“.",
  "Applied “{name}”, but its RAW white balance couldn’t be applied: {message}. The white balance is back to the photograph’s.":
    "Použita předvolba „{name}“, ale její vyvážení bílé RAW nešlo použít: {message}. Bylo obnoveno původní vyvážení bílé fotografie.",
  "Couldn’t apply “{name}”: {message}": "Předvolbu „{name}“ se nepodařilo použít: {message}",
  "Couldn’t apply “{name}”: the file is too large to be a preset.": "Předvolbu „{name}“ se nepodařilo použít: soubor je na předvolbu příliš velký.",
  "Couldn’t read “{file}”: {message}": "Soubor „{file}“ se nepodařilo přečíst: {message}",
  "Exporting LUT…": "Exportuji LUT…",
  "Exported {filename}.": "Exportován soubor {filename}.",
  "Couldn’t export the LUT: {message}": "LUT se nepodařilo exportovat: {message}",
  "Preparing link…": "Připravuji odkaz…",
  "Enter a valid name for a link.": "Pro vytvoření odkazu zadejte platný název.",
  "Link copied.": "Odkaz byl zkopírován.",
  "Select the link and copy it.": "Označte odkaz a zkopírujte ho.",
  "Couldn’t make a link: {message}": "Odkaz se nepodařilo vytvořit: {message}",
  "Couldn’t export the preset: {message}": "Předvolbu se nepodařilo exportovat: {message}",
  "Reading the preset…": "Načítám předvolbu…",
  "This preset can’t be used: {message}": "Tuto předvolbu nelze použít: {message}",
  "{film} · scanned directly": "{film} · skenováno přímo",
  "Couldn’t save {what}: {message}": "Nepodařilo se uložit {what}: {message}",
  "the preset": "předvolbu",

  // ---- Průvodce --------------------------------------------------------------

  "Tutorial navigation": "Navigace průvodce",
  "Tutorial · {index} of {total}": "Průvodce · {index} z {total}",
  "Step {index} of {total}: {title}": "Krok {index} z {total}: {title}",
  "Loading sample…": "Načítám ukázku…",
  "Returning to the editor…": "Vracím se do editoru…",
  "Something went wrong": "Něco se pokazilo",
  "Uses a sample photo. About 2 minutes, or take your time. Try the controls as you go. Each step starts fresh.":
    "Použije ukázkovou fotografii. Zabere asi 2 minuty, nebo jděte vlastním tempem. Během průvodce si můžete volně zkoušet ovládací prvky — každý krok začíná načisto.",
  "Restoring your photo, edits and layout.": "Obnovuji vaši fotografii, úpravy a rozvržení.",
  "Next": "Další",
  "Back": "Zpět",
  "Finish": "Dokončit",
  "End tour": "Ukončit průvodce",
  "Reset step": "Resetovat krok",
  "Retry": "Zkusit znovu",
  "Couldn't restore the editor: {message}": "Editor se nepodařilo obnovit: {message}",
  "Take a quick tour?": "Chcete si projít rychlého průvodce?",
  "The tutorial uses a sample photo and default settings. Your current photo and edits will be restored when you leave.":
    "Průvodce používá ukázkovou fotografii a výchozí nastavení. Vaše aktuální fotka a úpravy se po ukončení obnoví.",
  "Try the controls as you go. Each step starts fresh.": "Ovládací prvky si můžete zkoušet za pochodu. Každý krok začíná načisto.",
  "Finish or cancel your crop before starting the tutorial.": "Před spuštěním průvodce dokončete nebo zrušte ořez.",
  "Finish the current operation before starting the tutorial.": "Před spuštěním průvodce dokončete probíhající operaci.",
  "The sample couldn't be rendered. Try again or return to the editor.": "Ukázku se nepodařilo vykreslit. Zkuste to znovu nebo se vraťte do editoru.",
  "The photo took too long to develop. Try again or return to the editor.": "Vyvolávání fotografie trvalo příliš dlouho. Zkuste to znovu nebo se vraťte do editoru.",
  "Couldn't open the sample. Check your connection, or save Sample 1 for offline use.": "Ukázku se nepodařilo otevřít. Zkontrolujte připojení nebo uložte Ukázku 1 pro offline použití.",
  "Couldn't reopen your photograph. Please retry.": "Vaši fotografii se nepodařilo znovu otevřít. Zkuste to prosím znovu.",
  "You’re ready. Film and paper shape the look; Prep’s Exposure sets the brightness. Reopen Tutorial whenever you like.":
    "Můžete začít. Film a papír určují charakter snímku; Expozice v Přípravě nastavuje jas. Průvodce můžete kdykoli otevřít znovu.",

  "Choose your film": "Vyberte si film",
  "Each film responds differently to light and colour. Your choice shapes the photo’s colours, contrast, and grain. Start here to find a character you like—then use the other controls to fine-tune it.":
    "Každý film reaguje na světlo a barvy jinak. Vaše volba určuje barevnost, kontrast i zrno snímku. Začněte tady a najděte charakter, který se vám líbí — pak ho dolaďte ostatními ovládacími prvky.",
  "Choose your print": "Vyberte si fotopapír",
  "In a darkroom, light passes through the negative onto photographic paper. The paper adds its own colour and contrast, changing the final photo. Try a few papers with the same film—the difference can be surprisingly large.":
    "V temné komoře prochází světlo negativem na fotopapír. Papír přidá vlastní barevný nádech a kontrast, čímž promění výslednou fotografii. Vyzkoušejte ke stejnému filmu několik papírů — rozdíl bývá překvapivě velký.",
  "Start from the right brightness": "Začněte se správným jasem",
  "Match camera brightness starts a RAW about as bright as your camera showed it (or a JPEG, PNG or TIFF as bright as the original file), and keeps it there when you change film or paper. With it off, Auto exposure meters the photo like a camera: Center-weighted favours the middle; Highlight-weighted favours bright areas and usually gives a darker result.":
    "„Přizpůsobit jasu fotoaparátu“ otevře RAW přibližně stejně jasný jako jeho náhled ve fotoaparátu (nebo JPEG, PNG či TIFF stejně jasný jako původní soubor) a udrží ho tak i při změně filmu nebo papíru. Po vypnutí měří automatická expozice jako fotoaparát: se zdůrazněným středem dává přednost středu snímku, se zdůrazněnými světly chrání jasná místa a výsledek bývá tmavší.",
  "Match is on for every new photo, which hides the meter. Here it starts off: turn it on to compare.":
    "Přizpůsobení jasu je u každé nové fotografie zapnuté, takže měření expozice není vidět. Tady je na začátku vypnuté — zapněte ho pro porovnání.",
  "Make it brighter or darker": "Zesvětlete nebo ztmavte",
  "Prep adjusts your photo before the film sees it. Raise Exposure to brighten the photo; lower it to darken it. Tone, Color and Detail, further down in Prep, work the same way.":
    "Příprava upravuje fotografii ještě předtím, než dopadne na film. Zvýšením Expozice snímek zesvětlíte, snížením ztmavíte. Sekce Tóny, Barva a Detail níže v Přípravě fungují stejně.",
  "Exposure adds to the starting brightness, so your change stays when you switch film or paper.":
    "Expozice se přičítá k výchozímu jasu, takže vaše úprava zůstane zachována i při přepnutí filmu nebo papíru.",
  "Change how the film sees light": "Změňte, jak film vnímá světlo",
  "This changes how much light reaches the simulated film, affecting colour, contrast, and grain. With the enlarger’s Exposure compensation on, print brightness stays roughly steady. To make the photo lighter or darker, use Prep’s Exposure instead.":
    "Toto nastavení mění množství světla dopadajícího na simulovaný film, což ovlivňuje barvy, kontrast i zrno. Při zapnuté kompenzaci expozice ve zvětšováku zůstává jas zvětšeniny přibližně stejný. Chcete-li fotku celkově zesvětlit nebo ztmavit, použijte raději Expozici v Přípravě.",
  "Small film, bigger texture": "Menší film, výraznější textura",
  "Smaller film needs more enlargement to make the same-sized picture, so grain and glow appear larger. Lower this value for more visible texture; raise it for a finer look. It doesn’t crop your photo.":
    "Menší film vyžaduje větší zvětšení pro stejně velkou fotografii, takže zrno i záře vypadají větší. Snížením hodnoty zvýrazníte texturu, zvýšením získáte jemnější obraz. Fotografie se přitom neořezává.",
  "Let highlights glow": "Nechte světla jemně zazářit",
  "Some light passes through film and reflects back into it, creating a warm glow around bright highlights. Raise Amount for a stronger glow, or Spatial scale to spread it wider. Look around lamps, reflections, and bright edges.":
    "Část světla projde filmem a odrazí se zpět do emulze, čímž kolem jasných světel vznikne teplá červenavá záře. Zvýšením Množství ji zesílíte, prostorovým měřítkem ji rozšíříte dál. Sledujte lampy, odlesky a jasné hrany.",
  "Soften with a mist filter": "Zjemněte obraz difuzním filtrem",
  "Photographers put diffusion filters in front of the lens so highlights bloom into a soft halo and shadows lift a little. A Black Pro-Mist is on here: switch Lens Diffusion off and on to compare, try another Filter, or raise Strength for a stronger glow.":
    "Fotografové dávají před objektiv difuzní filtry, aby se světla rozlila do jemné záře a stíny se lehce projasnily. Tady je zapnutý Black Pro-Mist: vypněte a zapněte Difuzní filtr pro srovnání, zkuste jiný Filtr nebo zvyšte Sílu.",
  "Colour shaped by chemistry": "Barvy tvarované chemií",
  "During development, chemicals released in one colour layer slow development in nearby layers. This helps separate colours and makes edges look crisper. Lower Amount for gentler colour and less edge contrast.":
    "Během vyvolávání uvolňuje jedna barevná vrstva chemické látky, které zpomalují vyvolání sousedních vrstev. To zlepšuje separaci barev a zvýrazňuje ostrost hran. Snížením Množství dosáhnete jemnějších barev i měkčích přechodů.",
  "Find every control": "Najděte všechna nastavení",
  "The Lab shows the controls most photos need. Turn on Advanced controls in Settings to see every camera, film, print and scan setting, like grain size, preflash and the scanner.":
    "Temná komora ukazuje nastavení, která potřebuje většina snímků. Zapněte Pokročilé ovládací prvky v Nastavení, abyste viděli úplně vše pro fotoaparát, film, zvětšovák i skener — například velikost zrna, předosvit nebo skener.",
  "Open ⚙ Settings → Advanced controls.": "Otevřete ⚙ Nastavení → Pokročilé ovládací prvky.",
  "Keep a look you like": "Uložte si oblíbený vzhled",
  "Save your settings as a preset to reuse them on other photos. Export it to share the look, or send it as a link.":
    "Uložte si svá nastavení jako předvolbu a snadno je použijte na dalších fotografiích. Můžete ji exportovat jako soubor nebo sdílet odkazem.",

  // ---- Stavy a nápovědní štítky ----------------------------------------------

  "Some settings are hidden. ": "Některá nastavení jsou skryta. ",
  "Settings › Advanced controls": "Nastavení › Pokročilé ovládací prvky",
  " shows them all.": " zobrazí všechna.",
  "Starting…": "Spouštím…",
  "{backend} · {n} threads": "{backend} · {n} vláken",
  "{backend} · 1 thread": "{backend} · 1 vlákno",
  "Developing": "Vyvolávám",
  "Downloading": "Stahuji",
  "Downloading {percent}": "Stahuji {percent}",
  "Loading Original": "Načítám originál",
  "Preview": "Náhled",
  "shown at {percent}": "zobrazeno v {percent}",
  "The preview shows {percent} of these pixels. {note}; inspect grain in an exported file.\n{stages}":
    "Náhled zobrazuje {percent} těchto pixelů. {note}; zrno kontrolujte v exportovaném souboru.\n{stages}",
  "Exports here develop {width} × {height}; enable Full-resolution export in Settings to export all of them":
    "Export zde vyvolá {width} × {height}; zapněte v Nastavení Export v plném rozlišení pro export všech pixelů",
  "Exports develop all of them": "Export vyvolá všechny pixely",
  "Matching…": "Přizpůsobuji jas…",
  "Starts at {value} EV to match the camera.": "Začíná na {value} EV podle jasu fotoaparátu.",
  "Starts at {value} EV to match the camera, held back to protect highlights.": "Začíná na {value} EV podle jasu fotoaparátu (omezeno pro ochranu světel).",
  "Starts at {value} EV to match the original.": "Začíná na {value} EV podle jasu originálu.",
  "Starts at {value} EV to match the original, held back to protect highlights.": "Začíná na {value} EV podle jasu originálu (omezeno pro ochranu světel).",
  "Click to type a value": "Kliknutím zadáte přesnou hodnotu",
  "Reset to {value}": "Resetovat na {value}",
  "Reset {title}": "Resetovat {title}",
  "About {label}": "O položce {label}",
  "{title} on or off": "Zapnout nebo vypnout {title}",
  "{title} border": "Rámeček {title}",
  "Reset Adjustments": "Resetovat úpravy",
  "Restore the defaults while keeping the film, paper and rotation.": "Obnoví výchozí hodnoty a zachová film, papír i otočení.",
  "35mm needs a 3:2 or 3:4 photograph. This one is {ratio}.": "Styl 35mm vyžaduje fotografii 3:2 nebo 3:4. Tato má poměr {ratio}.",
  "Downloading the {style} border… {percent}": "Stahuji rámeček {style}… {percent}",

  // ---- Zprávy a chyby --------------------------------------------------------

  "Render failed": "Vykreslení selhalo",
  "Export failed": "Export selhal",
  "Balance Print failed": "Vyvážení zvětšeniny selhalo",
  "Print balanced: magenta {m}, yellow {y}": "Zvětšenina vyvážena: purpurová {m}, žlutá {y}",
  "Couldn't open {name}": "Soubor {name} se nepodařilo otevřít",
  "Rendering {width}×{height} for export…": "Vykresluji {width}×{height} pro export…",
  "Decoding {width}×{height} for export…": "Dekóduji {width}×{height} pro export…",
  "Exporting {width}×{height} ({done}/{total})…": "Exportuji {width}×{height} ({done}/{total})…",
  "Encoding {width}×{height} JPEG…": "Kóduji JPEG {width}×{height}…",
  "Exported.": "Exportováno.",
  "Save or share…": "Uložit nebo sdílet…",
  "Apply or cancel the crop before exporting": "Před exportem použijte nebo zrušte ořez",
  "The engine didn't start: {message}": "Výpočetní jádro se nespustilo: {message}",
  "the engine crashed ({error})": "výpočetní jádro spadlo ({error})",
  "the engine crashed: {message}": "výpočetní jádro spadlo: {message}",
  "the engine stopped": "výpočetní jádro se zastavilo",
  "WebGPU isn't available here ({message}); using the CPU engine.": "WebGPU zde není k dispozici ({message}); používám CPU.",
  " Trying again without presenting from the GPU.": " Zkouším znovu bez přímého vykreslení z GPU.",
  " Switched to the CPU engine.": " Přepnuto na výpočet přes CPU.",
  "{what}: {message}": "{what}: {message}",
  "{what}: {message}.{note}": "{what}: {message}.{note}",
  "The RAW white balance couldn't be applied": "Vyvážení bílé RAW se nepodařilo použít",
  "No reliable brightness match with these settings.": "Při tomto nastavení nelze jas spolehlivě přizpůsobit.",
  "The camera preview couldn’t be read.": "Náhled z fotoaparátu se nepodařilo přečíst.",
  "The photograph couldn’t be read for matching.": "Fotografii se nepodařilo přečíst pro přizpůsobení jasu.",
  "The original couldn't be shown: {message}": "Originál se nepodařilo zobrazit: {message}",
  "The border couldn't be downloaded: {message}": "Rámeček se nepodařilo stáhnout: {message}",
  "Negs ran out of memory and reloaded. Film and paper previews are now off to save memory.":
    "Aplikaci Negs došla paměť a znovu se načetla. Pro úsporu paměti byly vypnuty náhledy filmů a papírů.",
  "Negs ran out of memory during a full-resolution export and reloaded. Exports are now limited to 4.4 MP to save memory.":
    "Při exportu v plném rozlišení došla paměť a Negs se znovu načetl. Pro úsporu paměti je export nyní omezen na 4,4 Mpx.",
  "Couldn't load sample choices: {message}": "Seznam ukázkových fotek se nepodařilo načíst: {message}",
  "Sample {n}": "Ukázka {n}",
  "Open the next sample photo": "Otevřít další ukázkovou fotku",
  "Connect to switch to another sample": "Pro přepnutí na jinou ukázku se připojte k internetu",

  // ---- Offline, aktualizace a instalace --------------------------------------

  "Saving Negs for offline use…": "Ukládám Negs pro offline použití…",
  "Saving Negs for offline use": "Ukládám Negs pro offline použití",
  "Saving everything for offline use": "Ukládám vše pro offline použití",
  "Downloading a new version": "Stahuji novou verzi",
  "{what}… {percent}": "{what}… {percent}",
  "Offline · {size} saved": "Offline · uloženo {size}",
  "Save all ({size})": "Uložit vše ({size})",
  "Every border and spectral table, and the sample photo, for use offline": "Všechny rámečky, spektrální tabulky i ukázková fotografie pro offline použití",
  "Clear": "Vymazat",
  "Remove what Negs saved for offline use": "Smazat data uložená pro offline použití",
  "Removed what Negs saved for offline use. It's saved again the next time Negs opens.":
    "Offline data aplikace Negs byla smazána. Při příštím otevření se znovu uloží.",
  "Not everything could be saved for offline use: {error}": "Nepodařilo se uložit vše pro offline použití: {error}",
  "The new version couldn't be downloaded": "Novou verzi se nepodařilo stáhnout",
  "Couldn't save Negs for offline use": "Negs se nepodařilo uložit pro offline použití",
  "{text} ({error}). It tries again the next time Negs opens.": "{text} ({error}). Při příštím spuštění se to zkusí znovu.",
  "A new version of Negs is ready.": "Nová verze Negs je připravena.",
  "Negs was updated in another window.": "Negs byl aktualizován v jiném okně.",
  "Reload": "Obnovit",
  "{text} Reload to use it.": "{text} Obnovte stránku pro použití.",
  "Reloads Negs; the photograph you have open closes": "Obnoví Negs; aktuálně otevřená fotografie se zavře",
  "Use Negs as an app, offline too.": "Používejte Negs jako aplikaci, i bez internetu.",
  "Use Negs as an app: in Safari's Share menu, choose Add to Home Screen.":
    "Používejte Negs jako aplikaci: v menu Sdílet v Safari zvolte „Přidat na plochu“.",
  "Use Negs as an app: File → Add to Dock.": "Používejte Negs jako aplikaci: Soubor → Přidat do Docku.",
  "Install app": "Nainstalovat aplikaci",
  "Don't show again": "Znovu nezobrazovat",

  // ---- Potvrzení odchodu -----------------------------------------------------

  "Leave without exporting?": "Odejít bez exportu?",
  "Leave": "Odejít",
  "Stay": "Zůstat",
  "Your edits to this photo haven't been exported. Negs doesn't keep them, so leaving discards them.":
    "Vaše úpravy této fotografie nebyly exportovány. Negs je neukládá, takže odchodem o ně přijdete.",

  // ---- Nápovědy prvků (help.js) ----------------------------------------------

  "The film the photograph is shot on: its colour response, contrast, grain and halation, from the stock’s measured data.":
    "Film, na který je fotografie exponována: jeho barevná odezva, kontrast, zrno i halace vycházejí z naměřených dat daného materiálu.",
  "The paper the negative is printed on: its contrast, colour and blacks. Changing the film picks the paper it was made for.":
    "Fotopapír, na který se negativ zvětšuje: jeho kontrast, barva i hloubka černé. Při změně filmu se automaticky vybere doporučený papír.",
  "How the RAW’s colours are balanced before the film. As Shot uses the camera’s setting; Daylight and Tungsten balance for that light; Custom sets temperature and tint. Presets set it too, as they do in the Python app.":
    "Jak se před filmem vyváží barvy RAWu. „Dle snímku“ použije nastavení fotoaparátu; Denní světlo a Žárovka vyváží podle příslušného zdroje; Vlastní nastaví teplotu a odstín. Stejně jako v Python verzi ho ukládají i předvolby.",
  "The colour of the light to balance for, in kelvin. Lower makes the photograph cooler, higher warmer; 6504 K is Daylight.":
    "Barevná teplota zdroje světla v kelvinech. Nižší hodnota fotografii ochladí, vyšší oteplí; 6504 K odpovídá dennímu světlu.",
  "1 is neutral. Higher is greener, lower more magenta.": "1 je neutrální. Vyšší hodnota posouvá do zelena, nižší do purpurova.",
  "Which part of the photograph the meter reads. Average and Median read the whole frame; Center-Weighted, Partial and Multi-Zone favour the centre; Matrix weighs a 5 × 5 grid; Highlight-Weighted favours bright areas, to keep them from clipping.":
    "Kterou část snímku měří expozimetr. Průměrové a Mediánové měří celé pole; Se zdůrazněným středem, Částečné a Vícezónové upřednostňují střed; Maticové váží mřížku 5 × 5; Se zdůrazněnými světly chrání světlá místa před přepalem.",
  "Darkens (left) or brightens (right) the brightest parts of the scene before the film sees them. Far left recovers highlights that would otherwise crowd the film’s shoulder.":
    "Ztmaví (doleva) nebo zesvětlí (doprava) nejjasnější části scény ještě před dopadem na film. Zcela vlevo obnoví světla, která by se jinak stlačila do ramene křivky filmu.",
  "Brightens (right) or darkens (left) the darkest parts of the scene before the film sees them.":
    "Zesvětlí (doprava) nebo ztmaví (doleva) nejtmavší části scény ještě před dopadem na film.",
  "Spreads the scene’s tones apart or draws them together around the mid-tones, before the film adds its own contrast.":
    "Roztáhne nebo stáhne tóny scény kolem středních tónů ještě předtím, než svůj kontrast přidá samotný film.",
  "Raises or lowers the scene’s blacks, with less effect on brighter tones.": "Zvedá nebo stahuje černý bod scény s menším vlivem na jasnější tóny.",
  "Brightens or darkens the scene’s brighter tones, with less effect on the blacks.": "Zesvětluje nebo ztmavuje jasnější tóny scény s menším vlivem na černou.",
  "Strengthens or mutes muted colours more than colours that are already strong, before the film.":
    "Před filmem zesiluje nebo tlumí nevýrazné barvy víc než barvy, které už jsou syté.",
  "Strengthens or mutes all colours evenly, before the film.": "Před filmem rovnoměrně zesiluje nebo tlumí všechny barvy.",
  "Local contrast in the mid-tones: right adds texture and clarity, left softens it.":
    "Místní kontrast ve středních tónech: doprava přidá texturu a zřetelnost, doleva obraz zjemní.",
  "The file holds linear values, without the colour space’s curve.": "Soubor obsahuje lineární hodnoty bez křivky barevného prostoru.",
  "The colour space the file’s values are in.": "Barevný prostor, ve kterém jsou uloženy hodnoty souboru.",
  "Decodes the colour space’s curve (its gamma) to linear light. Turn it off for files that are already linear.":
    "Převede gama křivku barevného prostoru na lineární světlo. Vypněte u souborů, které už jsou lineární.",
  "Darkens (left) or lightens (right) the edges and corners of the cropped photograph, inside any border. 0 is off. Saved in presets.":
    "Ztmaví (doleva) nebo zesvětlí (doprava) okraje a rohy oříznuté fotografie uvnitř případného rámečku. 0 je vypnuto. Ukládá se do předvoleb.",
  "How far the vignette reaches toward the centre: left pulls it closer in, right pushes it out to the corners.":
    "Jak daleko vinětace zasahuje ke středu: doleva se přiblíží ke středu, doprava ustoupí k rohům.",
  "Shape of the vignette: left follows the rectangular edges, 0 is an ellipse matching the frame, right makes it circular.":
    "Tvar vinětace: doleva kopíruje obdélníkové okraje, 0 je elipsa odpovídající poměru snímku, doprava se blíží kruhu.",
  "How softly the vignette fades in: 0 gives a sharp edge, higher gives a broad, gradual falloff.":
    "Jak měkce vinětace přechází do obrazu: 0 dává ostrý okraj, vyšší hodnota dlouhý pozvolný přechod.",
  "Over- or underexposes the film. With Enlarger › Exposure compensation on (the default), the print makes up for it: mid-tones keep their brightness while the negative’s density, grain and highlight and shadow detail change. To make the photograph brighter, use Prep › Exposure.":
    "Přeexponuje nebo podexponuje film. Při zapnuté kompenzaci expozice ve zvětšováku (výchozí) to zvětšenina vyrovná: střední tóny si udrží jas, zatímco se mění hustota negativu, zrno a kresba ve světlech i stínech. Pro celkové zesvětlení fotky použijte Příprava › Expozice.",
  "The film the photograph was taken on, by the frame’s long edge. Grain, halation, scatter and diffusion are all sized on the film, so a smaller format shows them larger.":
    "Velikost políčka filmu podle delší hrany. Zrno, halace, rozptyl i difuze mají fyzické rozměry na filmu, takže na menším formátu působí větší.",
  "Softness of the taking lens, measured on the film. 0 is a perfect lens.": "Měkkost snímacího objektivu v měřítku filmu. 0 představuje ideálně ostrý objektiv.",
  "The filter in front of the lens. Glimmerglass is the subtlest and tightest; Black Pro-Mist a concentrated, warm halo that also lifts the shadows; Pro-Mist a wider glow; CineBloom the widest, warmest bloom.":
    "Filtr nasazený před objektivem. Glimmerglass je nejjemnější a nejtěsnější; Black Pro-Mist vytváří soustředěnou teplou záři a lehce zvedá stíny; Pro-Mist má širší záři; CineBloom nejširší a nejteplejší rozptyl.",
  "The filter’s grade, as sold: 1/8, 1/4, 1/2, 1 and 2. More spreads more light into the halo, which also lifts shadows and lowers contrast.":
    "Běžně prodávaná síla filtru: 1/8, 1/4, 1/2, 1 a 2. Vyšší stupeň rozptýlí více světla do záře, což zároveň zvedá stíny a snižuje kontrast.",
  "How far the halo spreads from each highlight, without changing how much light it takes.":
    "Jak daleko se záře šíří z každého jasného místa, aniž by se měnilo množství rozptýleného světla.",
  "Warms (right) or cools (left) the halo, on top of the filter’s own tint. 0 keeps the filter’s.":
    "Oteplí (doprava) nebo ochladí (doleva) záři navíc k vlastnímu zabarvení filtru. 0 ponechá přirozený odstín filtru.",
  "The share of diffused light kept close to each highlight. 1 is the filter’s own; the core, halo and bloom shares are balanced to add up.":
    "Podíl rozptýleného světla držený těsně u každého jasného místa. 1 je výchozí hodnota filtru; podíly jádra, záře a rozptylu jsou vzájemně vyvážené.",
  "The share of diffused light in the mid-sized halo. 1 is the filter’s own.": "Podíl rozptýleného světla ve střední záři. 1 je výchozí hodnota filtru.",
  "The share of diffused light in the wide bloom. 1 is the filter’s own.": "Podíl rozptýleného světla v širokém rozptylu. 1 je výchozí hodnota filtru.",
  "The mid-sized halo’s radius. 1 is the filter’s own.": "Poloměr střední záře. 1 je výchozí hodnota filtru.",
  "The wide bloom’s radius. 1 is the filter’s own.": "Poloměr širokého rozptylu. 1 je výchozí hodnota filtru.",
  "The film’s development contrast. 1 is normal development; higher is like pushing, lower like pulling.":
    "Kontrast vyvolání filmu. 1 odpovídá normálnímu procesu; vyšší hodnota působí jako push, nižší jako pull.",
  "Contrast of the film’s fastest, most light-sensitive layer, which records the shadows.":
    "Kontrast nejrychlejší, nejcitlivější vrstvy filmu, která zaznamenává stíny.",
  "Contrast of the film’s medium and slow layers, which record the mid-tones and highlights.":
    "Kontrast střední a pomalé vrstvy filmu, které zaznamenávají střední tóny a světla.",
  "Contrast of the film’s red-sensitive (cyan) layer alone. Uneven contrast between layers gives shadows and highlights opposite colour casts.":
    "Kontrast samotné červenocitlivé (azurové) vrstvy. Rozdílný kontrast mezi vrstvami vytváří opačné barevné nádechy ve stínech a světlech.",
  "Contrast of the film’s green-sensitive (magenta) layer alone.": "Kontrast samotné zelenocitlivé (purpurové) vrstvy.",
  "Contrast of the film’s blue-sensitive (yellow) layer alone.": "Kontrast samotné modrocitlivé (žluté) vrstvy.",
  "Developer running out in dense, brightly exposed areas: the highlights roll off more gently, mid-grey stays put. 0 is off.":
    "Vyčerpání vývojky v hustých, silně exponovaných místech: světla přecházejí měkčeji, střední šedá zůstává na místě. 0 je vypnuto.",
  "How coarse the grain is, from the film’s datasheet (RMS granularity). Fine films measure about 4, coarse ones 40.":
    "Hrubost zrna podle technického listu filmu (RMS zrnitost). Jemné filmy mají zhruba 4, hrubé až 40.",
  "Overall grain strength without changing crystal size. 1 is the film’s own grain, 0 turns grain off.":
    "Celková síla zrna beze změny velikosti krystalů. 1 odpovídá samotnému filmu, 0 zrno vypne.",
  "Couples the red, green and blue grain layers so they share random draws instead of speckling independently. 0 is the film’s own colour grain; higher shifts it toward neutral brightness grain without softening colour edges. Unlike Scanner › Color noise reduction, it acts inside the grain generator.":
    "Propojí červenou, zelenou a modrou vrstvu zrna, aby sdílely stejnou náhodnou strukturu namísto nezávislého barevného šumu. 0 zachová barevné zrno filmu; vyšší hodnoty jej posouvají k neutrálnímu jasovému zrnu bez zjemnění barevných hran. Na rozdíl od redukce barevného šumu ve skeneru působí přímo při vzniku zrna.",
  "Mixes medium and coarse clusters of the same grain into the fine grain while holding overall grain strength steady. 0 is the stock’s own fine grain; higher gives a looser, clumpier texture.":
    "Přimíchává střední a hrubší shluky téhož zrna do jemné struktury při zachování celkové síly zrna. 0 ponechá jemné zrno materiálu; vyšší hodnoty působí volněji a shlukovatěji.",
  "How wide the largest clumps of Clump variation reach, as a multiple of the grain blur. 4 is the default; higher looks looser and blotchier, lower stays tighter. Has no effect while Clump variation is 0.":
    "Jak daleko dosahují největší shluky jako násobek rozostření zrna. Výchozí je 4; vyšší hodnoty jsou volnější a skvrnitější, nižší jemnější. Nemá účinek, pokud je Shlukování zrna 0.",
  "Shifts a share of the grain into sparse bright neutral specks while dimming the rest so overall grain strength stays steady. 0 is off.":
    "Převede část energie zrna do řídkých jasných neutrálních teček a zbytek lehce ztlumí, aby celková síla zůstala stejná. 0 je vypnuto.",
  "How evenly the crystals are spread. Higher makes the grain peak in the mid-tones and ease off in the densest areas; lower lets it keep growing into them.":
    "Rovnoměrnost rozložení krystalů. Vyšší hodnota dává nejsilnější zrno ve středních tónech a slabší v nejhustších místech; nižší nechává zrno sílit i tam.",
  "The crystal size of one of the emulsion’s three sub-layers, relative to the film’s own. Larger crystals make coarser, stronger grain.":
    "Velikost krystalů jedné ze tří podvrstev emulze vzhledem k danému filmu. Větší krystaly tvoří hrubší a výraznější zrno.",
  "How far the dye cloud around each developed crystal spreads, on the film. Visible only at high magnification.":
    "Jak daleko se na filmu šíří barvivový oblak kolem každého vyvolaného krystalu. Viditelné pouze při velkém zvětšení.",
  "Softens the grain after it’s drawn, in pixels. Raise it for large exports, where a crystal covers several pixels; lower it for small ones.":
    "Zjemní vygenerované zrno v pixelech. U velkých exportů, kde jeden krystal pokrývá více pixelů, hodnotu zvyšte; u malých snižte.",
  "Restores the sharpness the grain blur takes away, without adding noise. Too much looks crunchy; 0 is off.":
    "Obnovuje ostrost ztracenou rozostřením zrna bez přidání dalšího šumu. Příliš vysoká hodnota působí drsně; 0 je vypnuto.",
  "The radius of that sharpening, in pixels.": "Poloměr tohoto doostření v pixelech.",
  "Blur of the grain’s finest structure, in µm. Only for extreme magnification.": "Rozostření nejjemnější struktury zrna v µm. Jen pro extrémní zvětšení.",
  "Size of the molecular clumps within the grain, in nm. Only for extreme magnification.": "Velikost molekulárních shluků uvnitř zrna v nm. Jen pro extrémní zvětšení.",
  "The red glow around bright highlights, from light reflecting off the back of the film base. 1 is the film’s own; films with little or no anti-halation layer glow most.":
    "Červená záře kolem jasných světel vzniklá odrazem světla od zadní strany podložky filmu. 1 odpovídá danému filmu; nejvíce září filmy se slabou nebo žádnou antihalační vrstvou.",
  "How far the halation glow spreads. 1 is the film’s own.": "Jak daleko se halace šíří. 1 odpovídá danému filmu.",
  "Light scattering sideways inside the emulsion, which softens the whole frame slightly. 1 is the film’s own and the most; lower is sharper than the film.":
    "Boční rozptyl světla uvnitř emulze, který celý snímek jemně změkčuje. 1 odpovídá samotnému filmu a je maximum; nižší hodnota je ostřejší.",
  "How far that scatter spreads. 1 is the film’s own; above it the whole frame softens quickly.":
    "Jak daleko se tento rozptyl šíří. 1 odpovídá samotnému filmu; nad tuto hodnotu celý snímek rychle měkne.",
  "How many times light bounces between the emulsion and the back of the base. Typically 2 or 3.":
    "Kolikrát se světlo odrazí mezi emulzí a zadní stranou podložky. Obvykle 2 až 3.",
  "How much of the glow each bounce keeps. Lower fades the later bounces faster.":
    "Kolik jasu si záře uchová při každém odrazu. Nižší hodnota rychleji tlumí další odrazy.",
  "Development inhibitor couplers: each colour layer holds back the others as it develops, which gives colour negative film its saturation and edge sharpness. 1 is the film’s own, 0 off.":
    "DIR vazebné složky: každá barevná vrstva při vyvolávání brzdí ostatní, což barevnému negativu dodává sytost i ostrost hran. 1 je hodnota filmu, 0 vypnuto.",
  "How far the inhibitor spreads in the emulsion, in µm. Wider makes bright areas hold back development past their edges, which reads as extra clarity; 5–20 µm is the useful range.":
    "Dosah inhibitoru v emulzi v µm. Větší rozsah zvýrazní ostrost na přechodech kolem světel; užitečný rozsah je 5–20 µm.",
  "The length of a faint, long-range tail on that spread, in µm, which gives large bright areas a broad, gentle falloff.":
    "Délka slabého dlouhého ocasu tohoto šíření v µm, který dává velkým světlým plochám široký, plynulý přechod.",
  "The share of the inhibitor in the long tail. 0 removes the tail.": "Podíl inhibitoru v dlouhém ocasu. 0 ocas odstraní.",
  "The density of the film base and fog (the orange mask of colour negatives). 1 is the film’s own. After changing it, use Balance Print.":
    "Hustota podložky filmu a závoje (oranžová maska barevných negativů). 1 odpovídá filmu. Po změně použijte Vyvážit zvětšeninu.",
  "Tilts the base’s density across the spectrum: right adds density in the reds and takes it from the blues, left the reverse.":
    "Naklání hustotu podložky napříč spektrem: doprava přidává hustotu v červené a ubírá v modré, doleva naopak.",
  "Adds or removes cyan in the film base. 1 is neutral.": "Přidává nebo ubírá azurovou v podložce filmu. 1 je neutrální.",
  "Adds or removes magenta in the film base. 1 is neutral.": "Přidává nebo ubírá purpurovou v podložce filmu. 1 je neutrální.",
  "Adds or removes yellow in the film base. 1 is neutral.": "Přidává nebo ubírá žlutou v podložce filmu. 1 je neutrální.",
  "The enlarger’s exposure time. 1 is a normal print; higher prints darker, lower lighter, as with a real enlarger.":
    "Expoziční čas zvětšováku. 1 je normální zvětšenina; vyšší hodnota tiskne tmavěji, nižší světleji — stejně jako u skutečného zvětšováku.",
  "Magenta filtration of the enlarger, in Kodak CC units from neutral. More magenta in the light makes the print greener; less makes it more magenta.":
    "Purpurová filtrace zvětšováku v jednotkách Kodak CC od neutrálu. Více purpurové ve světle dává zelenější zvětšeninu, méně ji posouvá do purpurova.",
  "Yellow filtration of the enlarger, in Kodak CC units from neutral. More yellow in the light makes the print bluer; less makes it more yellow.":
    "Žlutá filtrace zvětšováku v jednotkách Kodak CC od neutrálu. Více žluté ve světle dává modřejší zvětšeninu, méně ji posouvá do žluta.",
  "Prints the negative to the same mid-grey whatever its Negative exposure, as a printer would. Off, Negative exposure changes the print’s brightness, as with a fixed enlarger setting.":
    "Zvětší negativ na stejnou střední šedou bez ohledu na expozici negativu, jako automatická minilabová tiskárna. Po vypnutí mění Expozice negativu jas zvětšeniny jako při pevném nastavení zvětšováku.",
  "A brief, even exposure of the paper before the print: lifts the deepest shadows and lowers contrast. 0 is off.":
    "Krátké rovnoměrné osvícení papíru před hlavní expozicí: zvedne nejhlubší stíny a sníží kontrast. 0 je vypnuto.",
  "Magenta filtration for the preflash alone, in Kodak CC units, to tint the lifted shadows.":
    "Purpurová filtrace pouze pro předosvit v jednotkách Kodak CC k tónování prosvětlených stínů.",
  "Yellow filtration for the preflash alone, in Kodak CC units, to tint the lifted shadows.":
    "Žlutá filtrace pouze pro předosvit v jednotkách Kodak CC k tónování prosvětlených stínů.",
  "The filter under the enlarger lens. Glimmerglass is the subtlest and tightest; Black Pro-Mist a concentrated, warm halo; Pro-Mist a wider glow; CineBloom the widest, warmest bloom. On a print the glow spreads from the dark areas, the negative’s brightest.":
    "Difuzní filtr pod objektivem zvětšováku. Glimmerglass je nejjemnější a nejtěsnější; Black Pro-Mist vytváří soustředěnou teplou záři; Pro-Mist širší; CineBloom nejširší a nejteplejší. Na zvětšenině se záře šíří z tmavých ploch (nejsvětlejších míst negativu).",
  "The filter’s grade, as sold: 1/8, 1/4, 1/2, 1 and 2. More spreads more light into the halo, which softens the print and lowers its contrast.":
    "Stupeň filtru: 1/8, 1/4, 1/2, 1 a 2. Vyšší stupeň rozptýlí více světla do záře, což změkčí zvětšeninu a sníží kontrast.",
  "How far the halo spreads, without changing how much light it takes.": "Jak daleko se záře šíří, aniž by se měnilo množství rozptýleného světla.",
  "The share of diffused light kept close to its source. 1 is the filter’s own; the core, halo and bloom shares are balanced to add up.":
    "Podíl rozptýleného světla držený těsně u zdroje. 1 je výchozí hodnota filtru; podíly jádra, záře a rozptylu jsou vzájemně vyvážené.",
  "The core’s radius. 1 is the filter’s own.": "Poloměr jádra. 1 je výchozí hodnota filtru.",
  "The paper’s contrast, like a paper grade. 1 is the paper’s own.": "Kontrast papíru (obdoba tvrdosti/gradace papíru). 1 odpovídá samotnému papíru.",
  "Contrast of the paper’s fastest layer, which prints the photograph’s highlights.": "Kontrast nejrychlejší vrstvy papíru, která vykresluje světla fotografie.",
  "Contrast of the paper’s medium and slow layers, which print the mid-tones and shadows.":
    "Kontrast střední a pomalé vrstvy papíru, které vykreslují střední tóny a stíny.",
  "Contrast of the paper’s red-sensitive (cyan) layer alone. Uneven layers give shadows and highlights opposite casts that filtration can’t fix.":
    "Kontrast samotné červenocitlivé (azurové) vrstvy papíru. Rozdílné vrstvy způsobují opačné barevné nádechy ve stínech a světlech, které nelze odstranit filtrací.",
  "Contrast of the paper’s green-sensitive (magenta) layer alone.": "Kontrast samotné zelenocitlivé (purpurové) vrstvy papíru.",
  "Contrast of the paper’s blue-sensitive (yellow) layer alone.": "Kontrast samotné modrocitlivé (žluté) vrstvy papíru.",
  "Developer running out in the print’s dense, dark areas: the shadows roll off more gently, mid-grey stays put. 0 is off.":
    "Vyčerpání vývojky v hustých tmavých místech zvětšeniny: stíny přecházejí měkčeji, střední šedá zůstává na místě. 0 je vypnuto.",
  "The density of the paper’s base, its whitest white. 1 is the paper’s own.": "Hustota podložky papíru, tedy jeho nejbělejší bílá. 1 odpovídá samotnému papíru.",
  "Scales the cyan in the paper’s base. 1 is the paper’s own.": "Upravuje podíl azurové v podložce papíru. 1 odpovídá samotnému papíru.",
  "Scales the magenta in the paper’s base. 1 is the paper’s own.": "Upravuje podíl purpurové v podložce papíru. 1 odpovídá samotnému papíru.",
  "Scales the yellow in the paper’s base. 1 is the paper’s own.": "Upravuje podíl žluté v podložce papíru. 1 odpovídá samotnému papíru.",
  "A faint veil of room light reflecting off the print’s surface, which lifts the deepest blacks slightly.":
    "Jemný závoj okolního světla odrážejícího se od povrchu fotopapíru, který lehce zvedá nejhlubší černou.",
  "How unevenly the veil falls across the print, as on a textured surface.": "Jak nerovnoměrně závoj dopadá na papír, jako na strukturovaném povrchu.",
  "Softens the veil’s unevenness, in pixels.": "Zjemní nerovnoměrnost závoje v pixelech.",
  "Softness of the scanner’s lens, in pixels. 0 is off.": "Měkkost objektivu skeneru v pixelech. 0 je vypnuto.",
  "Takes the colour out of the grain, as a lab scanner’s software does: the grain keeps its texture, but its red, green and blue specks turn neutral. Colour edges stay put. 0 is off.":
    "Odstraní barvu ze zrna podobně jako software labového skeneru: zrno si zachová texturu, ale červené, zelené a modré tečky se stanou neutrálními. Barevné hrany zůstanou ostré. 0 je vypnuto.",
  "The radius of the scanner’s sharpening, in pixels.": "Poloměr doostření skeneru v pixelech.",
  "The strength of the scanner’s sharpening. 0 is off, for sharpening later in another app.":
    "Síla doostření skeneru. 0 je vypnuto pro případné pozdější doostření v jiné aplikaci.",
  "Sets the scan’s lightest tone to White level. Off, the highlights stay where the paper puts them. Mostly for slides.":
    "Nastaví nejsvětlejší tón skenu na Úroveň bílé. Při vypnutí zůstanou světla tam, kde je vykreslí papír. Užitečné hlavně u diapozitivů.",
  "The lightest tone with White correction on. 1 is full white.": "Nejsvětlejší tón při zapnuté korekci bílého bodu. 1 je plná bílá.",
  "Sets the scan’s darkest tone to Black level. Off, the shadows stay where the paper puts them. Mostly for slides.":
    "Nastaví nejtmavší tón skenu na Úroveň černé. Při vypnutí zůstanou stíny tam, kde je vykreslí papír. Užitečné hlavně u diapozitivů.",
  "The darkest tone with Black correction on. 0 is true black; higher lifts and fades the blacks.":
    "Nejtmavší tón při zapnuté korekci černého bodu. 0 je skutečná černá; vyšší hodnota černou zvedne a vybledí.",
  "Rolls colours the output colour space can’t hold back inside it, leaving colours within it untouched. ACES RGC is the industry standard; OKLCh, OKLrab and CAM16-UCS keep hue more evenly. Off clips them.":
    "Stáhne barvy mimo výstupní barevný prostor jemně dovnitř, zatímco barvy uvnitř ponechá nedotčené. ACES RGC je oborový standard; OKLCh, OKLrab a CAM16-UCS drží odstín rovnoměrněji. Při vypnutí se barvy oříznou.",
  "Pulls the photograph’s colours that lie outside what eyes can see (possible in wide-gamut RAWs) inside, before they become spectra. Off passes them as they are.":
    "Před převodem na spektra stáhne zpět barvy mimo rozsah lidského zraku (možné u širokogamutových RAWů). Při vypnutí projdou beze změny.",
  "Adapts the photograph’s white to the light the film was characterised in, with CAT16. Off uses CAT02.":
    "Přizpůsobí bílý bod fotografie světlu, pro které byl film měřen, metodou CAT16. Při vypnutí se použije CAT02.",
  "How each colour is turned into the spectrum of light the film is exposed to. Hanatos 2025 covers every visible colour; Mallett 2019 only sRGB, clipping the rest; Arctic 2026 is a newer method in testing; Athanor 2027 is built from measured colour charts and skin.":
    "Jak se každá barva převádí na spektrum světla dopadajícího na film. Hanatos 2025 pokrývá všechny viditelné barvy; Mallett 2019 pouze sRGB a zbytek ořeže; Arctic 2026 je novější testovaná metoda; Athanor 2027 je postaven na měřených vzornících a pleťových tónech.",
  "The filter’s grade, as sold: 1/8, 1/4, 1/2, 1 and 2. More spreads more light into the halo, which also lifts shadows and lowers contrast.":
    "Běžně prodávaná síla filtru: 1/8, 1/4, 1/2, 1 a 2. Vyšší stupeň rozptýlí více světla do záře, což zároveň zvedá stíny a snižuje kontrast.",
  "Meters the photograph and exposes the film so the metered area lands on mid-grey, as a camera's meter does. Exposure adds to it.":
    "Změří scénu a exponuje film tak, aby měřená oblast vyšla na střední šedou, podobně jako expozimetr fotoaparátu. Expozice se k tomu přičítá.",
  "How long the film develops, from the times the stock was measured at. Longer gives more density and contrast.":
    "Doba vyvolání filmu z časů, pro které byl materiál změřen. Delší čas dává vyšší hustotu i kontrast.",
  "How long the paper develops, from the times it was measured at. Longer gives deeper blacks and more contrast.":
    "Doba vyvolání papíru z časů, pro které byl změřen. Delší čas dává hlubší černou i vyšší kontrast.",

  // ---- Nápovědy skupin (help.js GROUPS) --------------------------------------

  "A diffusion filter on the camera lens: highlights bloom into a soft halo.": "Difuzní filtr před objektivem fotoaparátu: světla se rozlévají do jemné záře.",
  "Shapes how the film develops: its contrast, per layer and per colour.": "Upravuje průběh vyvolání filmu: kontrast pro každou vrstvu a barvu.",
  "The film’s silver grain, drawn from the stock’s measured granularity.": "Stříbrné zrno filmu vycházející z naměřené zrnitosti materiálu.",
  "Light scattering inside the film and bouncing back off its base: a red glow around bright highlights.":
    "Rozptyl světla uvnitř filmu a odraz od podložky: červenavá záře kolem jasných světel.",
  "Chemical crosstalk between the film’s colour layers: saturation and edge sharpness.":
    "Chemické ovlivňování mezi barevnými vrstvami filmu: sytost a ostrost hran.",
  "The colour and density of the clear film, the orange mask of colour negatives.":
    "Barva a hustota čiré podložky filmu (oranžová maska barevných negativů).",
  "Prints the negative: exposure time, colour filtration and preflash.": "Zvětšování negativu na papír: expoziční čas, barevná filtrace a předosvit.",
  "Shapes how the paper develops: its contrast, per layer and per colour.": "Upravuje vyvolání papíru: kontrast pro každou vrstvu a barvu.",
  "The colour and density of the paper itself, its whitest white.": "Barva a hustota samotného papíru, tedy jeho nejbělejší bílá.",
  "Room light reflecting off the print’s surface.": "Odraz okolního světla od povrchu zvětšeniny.",
  "Scans the finished print: sharpness, colour noise, and black and white points.": "Skenování hotové zvětšeniny: ostrost, barevný šum a černý či bílý bod.",
  "How colours enter and leave the spectral simulation.": "Jak barvy vstupují do spektrální simulace a jak z ní vystupují.",
  "How the file’s values are read: its colour space and curve.": "Jak se čtou hodnoty ze souboru: jeho barevný prostor a křivka.",
  "The colour space the preview develops in.": "Barevný prostor, ve kterém se náhled vyvolává.",
  "A diffusion filter on the enlarger lens: the print glows softly around its shadows.":
    "Difuzní filtr pod objektivem zvětšováku: zvětšenina měkce září kolem stínů.",

  // ---- Styly rámečků (border.js) ---------------------------------------------

  "A plain mat around the photograph.": "Jednoduchá pasparta kolem fotografie.",
  "A mat with a thin line around the photograph.": "Pasparta s tenkou linkou kolem fotografie.",
  "A 35mm negative strip with the film’s edge print. Needs a 3:2 or 3:4 photograph.":
    "Proužek kinofilmu 35mm s okrajem a popisem. Vyžaduje fotografii 3:2 nebo 3:4.",
  "Frames the photograph in a mat or a film frame. The preview always shows it; Include in export decides whether files get it.":
    "Zarámuje fotografii do pasparty nebo rámečku filmu. Náhled ho ukazuje vždy; volba Zahrnout do exportu určuje, zda se uloží i do souboru.",
  "The mat’s width, in percent of the photograph’s long edge.": "Šířka pasparty v procentech delší hrany fotografie.",
  "The line’s width, in percent of the photograph’s long edge.": "Tloušťka linky v procentech delší hrany fotografie.",
  "The mat’s colour.": "Barva pasparty.",
  "The line’s colour.": "Barva linky.",
  "Adds black around the film frame, in percent of the photograph’s long edge.": "Přidá černý okraj kolem rámečku filmu v procentech delší hrany fotografie.",
  "Adds white above and below, or at the sides, so Instagram shows the whole photograph in a 3:4 portrait post.":
    "Přidá bílé pruhy nahoře a dole (nebo po stranách), aby Instagram v příspěvku 3:4 zobrazil celou fotografii.",
  "Adds the border to exported photographs and saved previews.": "Přidá rámeček do exportovaných fotografií a uložených náhledů.",

  // ---- Barevné filtry pro ČB film a vysvětlení Expozice ---------------------

  "No glass in front of the lens.": "Bez filtru před objektivem.",
  "Lightens foliage; darkens red lips and skin a little, for a tanned look.": "Zesvětlí zeleň; rty a pleť mírně ztmaví pro opálený vzhled.",
  "Lightens foliage and darkens the sky a little. Kind to skin outdoors.": "Zesvětlí zeleň a lehce ztmaví oblohu. Příjemný pro portréty venku.",
  "Darkens blue sky a touch so clouds stand out. The everyday filter.": "Mírně ztmaví modrou oblohu, takže vyniknou mraky. Univerzální každodenní filtr.",
  "Darker sky, stronger clouds, less haze. Hides freckles and blemishes.": "Tmavší obloha, výraznější mraky, méně oparu. Potlačuje pihy a drobné vady pleti.",
  "Near-black blue sky, bright red and brick, pale skin and lips. Cuts haze hard.": "Téměř černá obloha, světlá červená a cihly, bledá pleť a rty. Výrazně potlačuje opar.",
  "Taking filters are made for black-and-white film. On colour film this one tints the whole photograph.":
    "Barevné filtry jsou určené pro černobílý film. Na barevném filmu obarví celou fotografii.",
  "Takes {stops} stop on {film}; auto exposure gives it.": "Na filmu {film} ubere {stops} EV; automatická expozice ji dorovná.",
  "Takes {stops} stops on {film}; auto exposure gives it.": "Na filmu {film} ubere {stops} EV; automatická expozice ji dorovná.",
  "Takes {stops} stop on {film}.": "Na filmu {film} ubere {stops} EV.",
  "Takes {stops} stops on {film}.": "Na filmu {film} ubere {stops} EV.",
  "Which colours the glass holds back. The film’s own spectral sensitivity decides how much lighter or darker each turns grey.":
    "Které barvy filtr zadrží. O tom, jak světlé nebo tmavé vyjdou v odstínech šedé, rozhoduje spektrální citlivost samotného filmu.",
  "A coloured glass in front of the lens for black-and-white film. It changes which colours turn light or dark grey, from the film’s own spectral sensitivity, not as a tint.":
    "Barevný skleněný filtr před objektivem pro černobílý film. Mění převod barev do světlé či tmavé šedé podle spektrální citlivosti filmu, nikoli prostým tónováním.",
  "Brighter or darker than the match, in stops. It stays when the match changes with the film, paper or a preset.":
    "Světlejší nebo tmavší než přizpůsobený jas, v EV. Úprava zůstane zachována i při změně filmu, papíru nebo předvolby.",
  "Brightens or darkens the scene before the film, in stops. Unlike Negative exposure, the print doesn’t make up for it.":
    "Zesvětlí nebo ztmaví scénu před filmem, v EV. Na rozdíl od Expozice negativu ji zvětšenina nevyrovná.",
  "The lens corrections couldn't be changed": "Korekce objektivu se nepodařilo změnit",
  "Show {group}": "Zobrazit {group}",
  "Everything else, at its default": "Vše ostatní ve výchozím nastavení",
  "keeps the photo’s film": "ponechá film fotografie",
  "keeps the photo’s paper": "ponechá papír fotografie",
  "Film and paper": "Film a papír",
  "White balance and metering": "Vyvážení bílé a měření",
  "Prep tone, color and detail": "Příprava: tóny, barva a detail",
  "On": "Zapnuto",
  "Film format": "Formát filmu",
  "Film development": "Vyvolání filmu",
  "Minimum density": "Minimální hustota",
  "Grain size": "Velikost zrna",
  "CAT16 adaptation": "Adaptace CAT16",
  "Cyan key": "Azurový klíč",
  "Magenta key": "Purpurový klíč",
  "Yellow key": "Žlutý klíč",
  "Density key": "Klíč hustoty",
  "Midtone contrast": "Kontrast středních tónů",
  "HyperTone": "HyperTone",
  "Auto balance": "Automatické vyvážení",
  "Scanner gamma": "Gama skeneru",
  "Scanner shoulder": "Rameno skeneru",
  "Scanner toe": "Pata skeneru",
  "Scanner saturation": "Sytost skeneru",
  "Vibrance damping": "Tlumení živosti barev",
  "Skin protection": "Ochrana pleti",
  "Blue protection": "Ochrana modré",
  "Shadow desat": "Desaturace stínů",
  "Highlight desat": "Desaturace světel",
  "Film-stage saturation": "Sytost ve fázi filmu",
  "Shadow tint": "Nádech stínů",
  "Midtone tint": "Nádech středních tónů",
  "Highlight tint": "Nádech světel",
  "Scanner white": "Bílý bod skeneru",
  "Scanner black": "Černý bod skeneru",
  "Neutral": "Neutrální",
  "Film glare": "Odlesk filmu",
  "white balance": "vyvážení bílé",
  "vignette": "vinětace",
  "film and paper": "film a papír",
  "film": "film",
  "paper": "papír",
  "border": "rámeček",
  ", ": ", ",
  "{group} without {names}": "{group} bez: {names}",
  "{names} only": "Pouze {names}",
  "white": "bílá",
  "black": "černá",
  "not printed": "bez tisku",
  "{film}, not printed": "{film}, bez tisku",
  "{film} on {paper}": "{film} na {paper}",
  "not on a negative": "neplatí pro negativ",
  "nothing set": "nic nenastaveno",
  "no border": "bez rámečku",
  "at default": "ve výchozím nastavení",
  "{ticked} of {n} changed": "{ticked} z {n} změněno",
  "{n} changed": "{n} změněno",
  "Lens corrections": "Korekce objektivu",
  "Corrects distortion, vignetting and colour fringing with the data the camera recorded for its lens.": "Koriguje zkreslení, vinětaci a chromatickou aberaci podle dat, která fotoaparát uložil pro svůj objektiv.",
  "Corrects distortion, vignetting and colour fringing with the Lensfun database’s measurements of the {lens}.": "Koriguje zkreslení, vinětaci a chromatickou aberaci podle měření objektivu {lens} v databázi Lensfun.",
  "Solid is a plain mat; Keyline adds a thin line around the photograph; Film is a 120 film frame; 35mm a negative strip with the film’s edge print.": "Plný je jednoduchá pasparta; Linka přidá tenkou linku kolem fotografie; Film je rámeček filmu 120; 35mm je pás negativu s potiskem okrajů.",
  "Open ⋯ → Export preset and tick what to save. Crop, image size and retouching always stay with each photo.": "Otevřete ⋯ → Exportovat preset a zaškrtněte, co se má uložit. Ořez, velikost snímku a retuš zůstávají vždy u každé fotografie.",
  "A 120 film frame with an irregular black edge.": "Rámeček filmu 120 s nepravidelným černým okrajem.",
  "Tick at least one.": "Zaškrtněte alespoň jednu položku.",
  "Save": "Uložit",
  "Crop, image size and retouching always stay with each photo.": "Ořez, velikost snímku a retuš zůstávají vždy u každé fotografie.",
};
