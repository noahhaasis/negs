#!/usr/bin/env python3
"""Verify committed Windows packages and prepare release assets.

  verify_package.py [--arch x64|arm64]
"""
import argparse
import hashlib
import io
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tomllib
import zipfile

# PE/COFF machine types: the packaged executables must all be built for --arch.
MACHINES = {"x64": 0x8664, "arm64": 0xAA64}


def pe_machine(data):
    if data[:2] != b"MZ":
        raise ValueError("Not a Windows executable")
    offset = struct.unpack_from("<I", data, 0x3C)[0]
    if data[offset:offset + 4] != b"PE\0\0":
        raise ValueError("Missing PE header")
    return struct.unpack_from("<H", data, offset + 4)[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arch", choices=sorted(MACHINES), default="x64")
    parser.add_argument("--winsparkle-dll", type=Path, help="Verify WinSparkle.dll architecture when bundled")
    parser.add_argument("--appcast-url", help="Verify this HTTPS feed URL is compiled into Negs.exe")
    parser.add_argument("--ed-public-key", help="Verify this Ed25519 public key is compiled into Negs.exe")
    args = parser.parse_args()
    arch = args.arch
    if bool(args.appcast_url) != bool(args.ed_public_key):
        raise ValueError("Supply both --appcast-url and --ed-public-key")
    if args.appcast_url and not args.winsparkle_dll:
        raise ValueError("Configured updates require --winsparkle-dll")
    root = Path(__file__).resolve().parents[1]
    git = ["git", "-c", f"safe.directory={root.as_posix()}", "-C", str(root)]
    commit = subprocess.check_output(git + ["rev-parse", "HEAD"], text=True).strip()
    version = tomllib.loads((root / "app/Cargo.toml").read_text())["package"]["version"]
    engine_version = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    installer_version = re.search(r"^AppVersion=(.+)$", (root / "windows/installer.iss").read_text(), re.M).group(1).strip()
    if not re.fullmatch(r"\d+\.\d+\.\d+", version) or version != engine_version or version != installer_version:
        raise ValueError("Windows app, installer and workspace release versions must match")
    dist = root / "target/windows-dist"
    sha = lambda data: hashlib.sha256(data).hexdigest()
    with zipfile.ZipFile(dist / "Negs-portable.zip") as package:
        if package.testzip() is not None:
            raise ValueError("Portable archive CRC failure")
        for name in ["Negs.exe", "spektrafilm-native.exe", "spektrafilm.exe", "spektrafilm-f64.exe"]:
            built = root / ("app/target/release" if name == "Negs.exe" else "target/release") / name
            data = package.read(name)
            if sha(data) != sha(built.read_bytes()):
                raise ValueError(f"Packaged executable differs from build: {name}")
            if pe_machine(data) != MACHINES[arch]:
                raise ValueError(f"{name} is built for machine {pe_machine(data):#06x}, not {arch}")
            if name == "Negs.exe" and args.appcast_url:
                if args.appcast_url.encode("utf-8") not in data:
                    raise ValueError("Negs.exe is missing the configured NEGS_APPCAST_URL")
                if args.ed_public_key.encode("utf-8") not in data:
                    raise ValueError("Negs.exe is missing the configured NEGS_ED_PUBLIC_KEY")
        if "WinSparkle.dll" in package.namelist():
            raise ValueError("Portable archive must not bundle WinSparkle.dll")
        if package.read("LICENSE") != (root / "LICENSE").read_bytes():
            raise ValueError("Packaged license differs from source")
        for name, source in [("OFL-Newsreader.txt", "app/fonts/OFL-Newsreader.txt"), ("OFL-BarlowCondensed.txt", "crates/spektrafilm-io/fonts/OFL-BarlowCondensed.txt"),
                             ("rawler-LICENSE.txt", "vendor/rawler/LICENSE"), ("LibRaw-LICENSE.LGPL.txt", "vendor/libraw/LICENSE.LGPL"),
                             ("LibRaw-LICENSE.CDDL.txt", "vendor/libraw/LICENSE.CDDL"), ("LibRaw-COPYRIGHT.txt", "vendor/libraw/COPYRIGHT"),
                             ("libheif-COPYING.txt", "vendor/libheif/COPYING"), ("libde265-COPYING.txt", "vendor/libde265/COPYING"),
                             ("x265-COPYING.txt", "vendor/x265/COPYING")]:
            if package.read(name) != (root / source).read_bytes():
                raise ValueError(f"Packaged licence differs from source: {name}")
        if not any(name.startswith("data/") for name in package.namelist()):
            raise ValueError("Missing packaged data")
        with zipfile.ZipFile(io.BytesIO(package.read("source.zip"))) as source:
            if source.testzip() is not None or source.comment.decode() != commit:
                raise ValueError("Source archive is corrupt or does not identify HEAD")
            for name in ["README.md", "app/src/main.rs", "windows/installer.iss", "windows/verify_package.py"]:
                if source.read(name) != subprocess.check_output(git + ["show", f"HEAD:{name}"]):
                    raise ValueError(f"Source archive differs from HEAD: {name}")
    if args.winsparkle_dll:
        dll = args.winsparkle_dll.read_bytes()
        if pe_machine(dll) != MACHINES[arch]:
            raise ValueError(f"WinSparkle.dll is built for machine {pe_machine(dll):#06x}, not {arch}")
    setup = dist / "Negs-Setup.exe"
    with setup.open("rb") as stream:
        if stream.read(2) != b"MZ":
            raise ValueError("Installer is missing its executable header")
    output = root / "target/windows-release"
    output.mkdir(parents=True, exist_ok=True)
    stem = f"Negs-{version}-windows-{arch}"
    checksums = []
    for original, suffix in [("Negs-Setup.exe", "-Setup.exe"), ("Negs-portable.zip", "-portable.zip")]:
        name = stem + suffix
        shutil.copy2(dist / original, output / name)
        checksums.append(f"{sha((output / name).read_bytes())}  {name}\n")
    # x64 keeps the checksum file name earlier releases used.
    sums = "SHA256SUMS-windows.txt" if arch == "x64" else f"SHA256SUMS-windows-{arch}.txt"
    (output / sums).write_text("".join(checksums), encoding="utf-8")
    print(f"Verified Windows {arch} {version} packages from {commit}")


if __name__ == "__main__":
    main()
