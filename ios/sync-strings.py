#!/usr/bin/env python3
"""Makes the iOS app's Simplified Chinese strings from the dictionaries the
web and Android apps already keep, so a translation is made once.

Keys are the English, as on the web (web/i18n.mjs) and Android (I18n.kt).
A key's translation is the first found in:

  web/locales/zh-CN.js                                  the web app's
  android/app/src/main/assets/locales/zh-CN.android.jsonc  Android's own
  ios/Negs/zh-CN.ios.jsonc                              iOS's own

Only keys that appear as string literals in ios/Negs/**/*.swift are kept;
they go to ios/Negs/zh-Hans.lproj/Localizable.strings, which tr() and
SwiftUI's literal labels read.

  ios/sync-strings.py           writes the file, lists untranslated labels
  ios/sync-strings.py --check   fails if the file is stale or a label is
                                untranslated (for CI)
"""
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCES = ROOT / "ios" / "Negs"
DICTIONARIES = [
    ROOT / "web" / "locales" / "zh-CN.js",
    ROOT / "android" / "app" / "src" / "main" / "assets" / "locales" / "zh-CN.android.jsonc",
    SOURCES / "zh-CN.ios.jsonc",
]
OUTPUT = SOURCES / "zh-Hans.lproj" / "Localizable.strings"

# Literals in these positions are shown to the user and must be translated.
SHOWN = re.compile(
    r'(?:\btr|\bText|\bButton|\bLabel|\bToggle|\bPicker|\bMenu|\bSection|\bTextField|\bLabeledContent'
    r'|navigationTitle|accessibilityLabel|Message\(text:)\(\s*"((?:[^"\\]|\\.)*)"'
)
LITERAL = re.compile(r'"((?:[^"\\\n]|\\.)*)"')
# Not words: identifiers, paths, SF Symbols, formats, units.
NOT_TEXT = re.compile(r'^[a-z0-9_.:/%-]*$|^[A-Z0-9_]+$|^[^A-Za-z]*$')


def parse(source):
    """The string pairs of a dictionary: JSON strings and // comments."""
    strings, i = [], 0
    while i < len(source):
        if source.startswith("//", i):
            j = source.find("\n", i)
            i = len(source) if j < 0 else j
        elif source[i] == '"':
            j = i + 1
            while source[j] != '"':
                j += 2 if source[j] == "\\" else 1
            strings.append(json.loads(source[i:j + 1]))
            i = j + 1
        else:
            i += 1
    assert len(strings) % 2 == 0, "an odd number of strings"
    return dict(zip(strings[0::2], strings[1::2]))


def swift_string(text):
    """A Swift literal's value: its escapes undone."""
    escapes = {"n": "\n", "t": "\t", "r": "\r", '"': '"', "'": "'", "\\": "\\", "0": "\0"}
    return re.sub(r'\\(u\{([0-9A-Fa-f]+)\}|.)',
                  lambda m: chr(int(m.group(2), 16)) if m.group(2) else escapes.get(m.group(1), m.group(1)), text)


def escape(text):
    return text.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n")


def main():
    check = "--check" in sys.argv
    dictionary = {}
    for path in DICTIONARIES:
        if path.exists():
            for key, value in parse(path.read_text()).items():
                dictionary.setdefault(key, value)

    used, shown = set(), set()
    for path in sorted(SOURCES.rglob("*.swift")):
        code = path.read_text()
        for m in LITERAL.finditer(code):
            if "\\(" not in m.group(1):
                used.add(swift_string(m.group(1)))
        for m in SHOWN.finditer(code):
            text = m.group(1)
            if "\\(" in text:
                continue
            text = swift_string(text)
            if not NOT_TEXT.match(text):
                shown.add(text)

    table = {k: dictionary[k] for k in sorted(used) if k in dictionary}
    body = "/* Made by ios/sync-strings.py from the web, Android and iOS dictionaries. Don't edit. */\n\n"
    body += "".join(f'"{escape(k)}" = "{escape(v)}";\n' for k, v in table.items())

    missing = sorted(shown - dictionary.keys())
    stale = not OUTPUT.exists() or OUTPUT.read_text() != body
    if check:
        if stale:
            print(f"{OUTPUT.relative_to(ROOT)} is out of date: run ios/sync-strings.py")
        for text in missing:
            print(f"untranslated: {text}")
        sys.exit(1 if stale or missing else 0)
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT.write_text(body)
    print(f"{len(table)} strings in {OUTPUT.relative_to(ROOT)}")
    for text in missing:
        print(f"untranslated: {text}")


if __name__ == "__main__":
    main()
