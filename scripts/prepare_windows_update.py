#!/usr/bin/env python3
"""Generate and verify a signed Windows WinSparkle appcast. Does not publish. Python 3.11+."""
import argparse
from email.utils import format_datetime
from datetime import datetime, timezone
import html
import os
from pathlib import Path
import re
import shutil
import subprocess
import urllib.error
import urllib.request
import xml.etree.ElementTree as ET
import zipfile

from macos_release import ROOT, metadata

SPARKLE = "http://www.andymatuschak.org/xml-namespaces/sparkle"
INSTALLER_ARGS = "/SILENT /SP- /NOICONS /CLOSEAPPLICATIONS /LAUNCH=1"
WINDOWS_ARCHES = ("x64", "arm64")
MIN_WINDOWS_VERSION = "10.0"

ET.register_namespace("sparkle", SPARKLE)


def parse_semver(value):
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)", (value or "").strip())
    if not match:
        raise ValueError(f"Expected numeric major.minor.patch version, got {value!r}")
    return tuple(int(part) for part in match.groups())


def item_version(item):
    value = item.findtext(f"{{{SPARKLE}}}version")
    if value:
        return value.strip()
    enclosure = item.find("enclosure")
    if enclosure is not None:
        return (enclosure.get(f"{{{SPARKLE}}}version") or "").strip()
    return ""


def check_previous_feed(data, version):
    new_version = parse_semver(version)
    tree = ET.fromstring(data)
    for item in tree.findall("./channel/item"):
        existing = item_version(item)
        if not existing:
            raise ValueError("Previous Windows appcast item is missing sparkle:version")
        if parse_semver(existing) >= new_version:
            raise ValueError("Windows version must be newer than every published version; never replace a released version")


def check_portable_configuration(archive, win_feed, public_key):
    """Negs.exe in the portable zip is identical to the installer's Negs.exe."""
    with zipfile.ZipFile(archive) as zipped:
        if "WinSparkle.dll" in zipped.namelist():
            raise ValueError(f"Portable archive {archive.name} must not bundle WinSparkle.dll")
        exe = zipped.read("Negs.exe")
    if win_feed.encode("utf-8") not in exe:
        raise ValueError(f"{archive.name}: Negs.exe is missing the configured Windows feed URL")
    if public_key.encode("utf-8") not in exe:
        raise ValueError(f"{archive.name}: Negs.exe is missing the configured Ed25519 public key")


def markdown_to_html(text):
    """Minimal safe Markdown subset for WinSparkle's embedded release-notes view."""
    def inline(line):
        escaped = html.escape(line, quote=True)
        escaped = re.sub(
            r"\[([^\]]+)\]\((https://[^)\s]+)\)",
            r'<a href="\2">\1</a>',
            escaped,
        )
        escaped = re.sub(r"`([^`]+)`", r"<code>\1</code>", escaped)
        escaped = re.sub(r"\*\*([^*]+)\*\*", r"<strong>\1</strong>", escaped)
        return escaped

    parts = []
    paragraph = []
    list_items = []

    def flush_paragraph():
        if paragraph:
            parts.append(f"<p>{inline(' '.join(paragraph))}</p>")
            paragraph.clear()

    def flush_list():
        if list_items:
            parts.append("<ul>\n" + "\n".join(f"<li>{inline(' '.join(item))}</li>" for item in list_items) + "\n</ul>")
            list_items.clear()

    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            flush_paragraph()
            flush_list()
            continue
        heading = re.match(r"^(#{1,3})\s+(.*)$", line)
        if heading:
            flush_paragraph()
            flush_list()
            level = min(len(heading.group(1)) + 1, 4)
            parts.append(f"<h{level}>{inline(heading.group(2))}</h{level}>")
        elif re.match(r"^[-*]\s+", line):
            flush_paragraph()
            list_items.append([re.sub(r"^[-*]\s+", "", line)])
        elif list_items:
            list_items[-1].append(line)
        else:
            paragraph.append(line)

    flush_paragraph()
    flush_list()
    return "\n".join(parts)


def build_feed(meta, enclosures, notes_md, previous_xml=None, pub_date=None):
    rss = ET.Element("rss", {"version": "2.0"})
    channel = ET.SubElement(rss, "channel")
    ET.SubElement(channel, "title").text = "Negs"
    ET.SubElement(channel, "link").text = f"https://github.com/{meta['repository']}/releases"
    ET.SubElement(channel, "description").text = "Negs Windows updates"
    ET.SubElement(channel, "language").text = "en"

    item = ET.SubElement(channel, "item")
    ET.SubElement(item, "title").text = f"Version {meta['version']}"
    ET.SubElement(item, "pubDate").text = pub_date or format_datetime(datetime.now(timezone.utc), usegmt=True)
    ET.SubElement(item, "link").text = f"https://github.com/{meta['repository']}/releases/tag/{meta['tag']}"
    ET.SubElement(item, f"{{{SPARKLE}}}version").text = meta["version"]
    ET.SubElement(item, f"{{{SPARKLE}}}shortVersionString").text = meta["version"]
    ET.SubElement(item, f"{{{SPARKLE}}}minimumSystemVersion").text = MIN_WINDOWS_VERSION
    ET.SubElement(item, "description").text = markdown_to_html(notes_md)

    for entry in enclosures:
        ET.SubElement(item, "enclosure", {
            "url": entry["url"],
            f"{{{SPARKLE}}}version": meta["version"],
            f"{{{SPARKLE}}}shortVersionString": meta["version"],
            f"{{{SPARKLE}}}os": f"windows-{entry['arch']}",
            f"{{{SPARKLE}}}installerArguments": INSTALLER_ARGS,
            f"{{{SPARKLE}}}edSignature": entry["signature"],
            "length": str(entry["length"]),
            "type": "application/octet-stream",
        })

    if previous_xml:
        prev_tree = ET.fromstring(previous_xml)
        for old_item in prev_tree.findall("./channel/item"):
            channel.append(old_item)

    ET.indent(rss, space="  ")
    return ET.tostring(rss, encoding="utf-8", xml_declaration=True) + b"\n"


def fetch_previous_feed(win_feed, mac_feed, build):
    try:
        with urllib.request.urlopen(win_feed, timeout=30) as response:
            return response.read(4 * 1024 * 1024)
    except urllib.error.HTTPError as error:
        if error.code != 404:
            raise
        if build == "1":
            return None
        # Allow bootstrapping the very first Windows feed only if the live Pages
        # site already serves the sibling macOS appcast (proves the host/path).
        try:
            with urllib.request.urlopen(mac_feed, timeout=30) as response:
                if response.status == 200:
                    return None
        except urllib.error.URLError:
            pass
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tools", type=Path, required=True, help="Directory holding Sparkle's sign_update binary")
    parser.add_argument("--artifacts", type=Path, required=True, help="Directory holding Windows release Setup.exe and portable.zip files")
    parser.add_argument("--site", type=Path, default=Path("dist/update-site"), help="Pages output directory")
    parser.add_argument("--snapshot", type=Path, help="Optional directory to also write an appcast-windows.xml release snapshot")
    parser.add_argument("--previous-feed", type=Path, help="Use a local feed for offline release rehearsals")
    parser.add_argument("--initial-feed", action="store_true", help="Offline rehearsal: start a brand-new feed without fetching live Pages")
    args = parser.parse_args()

    meta = metadata()
    if not meta["repository"] or not meta["windows_feed"]:
        raise ValueError("Release repository and updater configuration are required")
    key = os.environ.get("SPARKLE_PRIVATE_KEY", "").strip()
    if not key:
        raise ValueError("SPARKLE_PRIVATE_KEY is required")

    if args.previous_feed:
        previous = args.previous_feed.read_bytes()
    elif args.initial_feed:
        previous = None
    else:
        previous = fetch_previous_feed(meta["windows_feed"], meta["feed"], meta["build"])

    if previous:
        check_previous_feed(previous, meta["version"])

    sign_update = args.tools.resolve() / "sign_update"
    enclosures = []
    for arch in WINDOWS_ARCHES:
        stem = f"Negs-{meta['version']}-windows-{arch}"
        setup = args.artifacts / f"{stem}-Setup.exe"
        portable = args.artifacts / f"{stem}-portable.zip"
        if not setup.is_file():
            raise FileNotFoundError(f"Missing Windows installer: {setup}")
        if setup.read_bytes()[:2] != b"MZ":
            raise ValueError(f"Installer is missing MZ header: {setup}")
        if portable.is_file():
            check_portable_configuration(portable, meta["windows_feed"], meta["public_key"])
        else:
            raise FileNotFoundError(f"Missing Windows portable archive for binary verification: {portable}")

        # Pass private key on stdin, never argv or a file in the source/artifact tree.
        signed = subprocess.run(
            [str(sign_update), "-p", "--ed-key-file", "-", str(setup)],
            input=key + "\n",
            text=True,
            capture_output=True,
            check=True,
        )
        signature = signed.stdout.strip()
        if not signature:
            raise ValueError(f"sign_update produced an empty signature for {setup.name}")

        subprocess.run(
            ["swift", str(ROOT / "scripts/verify_update.swift"), meta["public_key"], signature, str(setup)],
            check=True,
        )
        enclosures.append({
            "arch": arch,
            "url": f"https://github.com/{meta['repository']}/releases/download/{meta['tag']}/{setup.name}",
            "signature": signature,
            "length": setup.stat().st_size,
        })

    notes_md = (ROOT / f"release/notes/{meta['version']}.md").read_text(encoding="utf-8")
    feed_bytes = build_feed(meta, enclosures, notes_md, previous_xml=previous)

    # Re-parse and verify the generated XML contains both expected enclosures.
    parsed = ET.fromstring(feed_bytes)
    latest = parsed.find("./channel/item")
    if latest is None or item_version(latest) != meta["version"]:
        raise ValueError("Generated appcast-windows.xml is missing the new release item")
    found_os = {enc.attrib.get(f"{{{SPARKLE}}}os") for enc in latest.findall("enclosure")}
    if found_os != {f"windows-{a}" for a in WINDOWS_ARCHES}:
        raise ValueError(f"Generated appcast-windows.xml has unexpected OS enclosures: {sorted(found_os)}")

    args.site.mkdir(parents=True, exist_ok=True)
    out = args.site / "appcast-windows.xml"
    out.write_bytes(feed_bytes)
    if args.snapshot:
        args.snapshot.mkdir(parents=True, exist_ok=True)
        shutil.copy2(out, args.snapshot / "appcast-windows.xml")
    print(f"Prepared verified Windows feed in {out} ({', '.join(WINDOWS_ARCHES)}).")


if __name__ == "__main__":
    main()
