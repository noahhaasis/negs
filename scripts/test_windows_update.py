import base64
from pathlib import Path
import tempfile
import unittest
import xml.etree.ElementTree as ET
import zipfile

from macos_release import metadata, windows_feed_url
from prepare_windows_update import (
    INSTALLER_ARGS,
    SPARKLE,
    build_feed,
    check_portable_configuration,
    check_previous_feed,
    markdown_to_html,
)


class WindowsUpdateTests(unittest.TestCase):
    def test_windows_feed_url_derivation(self):
        self.assertEqual(
            windows_feed_url(feed="https://owner.github.io/negs/appcast.xml", env={}),
            "https://owner.github.io/negs/appcast-windows.xml",
        )
        self.assertEqual(
            windows_feed_url(feed="https://updates.negs.app/v1/appcast.xml", env={}),
            "https://updates.negs.app/v1/appcast-windows.xml",
        )
        self.assertEqual(
            windows_feed_url(repository="Owner/Negs", env={}),
            "https://owner.github.io/Negs/appcast-windows.xml",
        )
        self.assertEqual(
            windows_feed_url(
                feed="https://owner.github.io/negs/appcast.xml",
                env={"WINDOWS_UPDATE_FEED_URL": "https://dl.negs.app/win.xml"},
            ),
            "https://dl.negs.app/win.xml",
        )
        with self.assertRaises(ValueError):
            windows_feed_url(env={"WINDOWS_UPDATE_FEED_URL": "http://dl.negs.app/win.xml"})

    def test_previous_feed_rejects_same_or_older_version(self):
        previous = (
            f'<rss version="2.0" xmlns:sparkle="{SPARKLE}"><channel>'
            f'<item><sparkle:version>0.21.0</sparkle:version></item>'
            f'</channel></rss>'
        ).encode("utf-8")
        check_previous_feed(previous, "0.21.1")
        check_previous_feed(previous, "0.22.0")
        check_previous_feed(previous, "1.0.0")
        for bad in ["0.20.9", "0.21.0"]:
            with self.assertRaises(ValueError):
                check_previous_feed(previous, bad)

    def test_portable_check_verifies_embedded_config_and_no_dll(self):
        feed = "https://owner.github.io/negs/appcast-windows.xml"
        key = base64.b64encode(bytes(range(32))).decode()
        with tempfile.TemporaryDirectory() as temp:
            archive = Path(temp) / "Negs-0.21.0-windows-x64-portable.zip"
            with zipfile.ZipFile(archive, "w") as z:
                z.writestr("Negs.exe", b"MZ\x00" + feed.encode() + b"\x00" + key.encode())
            check_portable_configuration(archive, feed, key)

            with self.assertRaises(ValueError):
                check_portable_configuration(archive, "https://wrong.example/appcast-windows.xml", key)

            with zipfile.ZipFile(archive, "w") as z:
                z.writestr("Negs.exe", b"MZ\x00" + feed.encode() + b"\x00" + key.encode())
                z.writestr("WinSparkle.dll", b"MZ")
            with self.assertRaises(ValueError):
                check_portable_configuration(archive, feed, key)

    def test_build_feed_preserves_history_and_sets_arch_enclosures(self):
        key = base64.b64encode(bytes(range(32))).decode()
        meta = metadata(env={"RELEASE_REPOSITORY": "owner/negs", "SPARKLE_PUBLIC_KEY": key})
        previous = (
            f'<rss version="2.0" xmlns:sparkle="{SPARKLE}"><channel>'
            f'<item><title>Version 0.20.0</title><sparkle:version>0.20.0</sparkle:version></item>'
            f'</channel></rss>'
        ).encode("utf-8")
        enclosures = [
            {"arch": "x64", "url": "https://example.test/x64.exe", "signature": "SIGX64", "length": 1234},
            {"arch": "arm64", "url": "https://example.test/arm64.exe", "signature": "SIGARM64", "length": 5678},
        ]
        xml_bytes = build_feed(meta, enclosures, "# Highlights\n- Faster **GPU** `export` <ok>", previous_xml=previous)
        root = ET.fromstring(xml_bytes)
        items = root.findall("./channel/item")
        self.assertEqual(len(items), 2)
        self.assertEqual(items[0].findtext(f"{{{SPARKLE}}}version"), meta["version"])
        self.assertEqual(items[1].findtext(f"{{{SPARKLE}}}version"), "0.20.0")
        encs = {e.attrib[f"{{{SPARKLE}}}os"]: e for e in items[0].findall("enclosure")}
        self.assertEqual(set(encs), {"windows-x64", "windows-arm64"})
        self.assertEqual(encs["windows-x64"].attrib[f"{{{SPARKLE}}}edSignature"], "SIGX64")
        self.assertEqual(encs["windows-arm64"].attrib[f"{{{SPARKLE}}}installerArguments"], INSTALLER_ARGS)
        self.assertIn("<strong>GPU</strong>", items[0].findtext("description"))
        self.assertIn("&lt;ok&gt;", items[0].findtext("description"))

    def test_markdown_to_html_escapes_html(self):
        rendered = markdown_to_html(
            "Wrapped line one\nline two.\n\n"
            "- item <script>x</script>\n  continued with [link](https://example.test/a) and [bad](javascript:alert(1))\n\n"
            "Plain `code`"
        )
        self.assertNotIn("<script>", rendered)
        self.assertIn("&lt;script&gt;", rendered)
        self.assertIn("<p>Wrapped line one line two.</p>", rendered)
        self.assertIn('<li>item &lt;script&gt;x&lt;/script&gt; continued with <a href="https://example.test/a">link</a>', rendered)
        self.assertNotIn('href="javascript:', rendered)
        self.assertIn("<code>code</code>", rendered)


if __name__ == "__main__":
    unittest.main()
