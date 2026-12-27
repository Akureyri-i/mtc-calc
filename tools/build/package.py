"""Builds the release program dist/MTC-Calculator.exe: mtc-hud with the `gui` feature (no console
window) and the `bundle` feature. The same source gives the same file, byte for byte, on any
Windows machine and on any day:

- It carries the fonts in assets/fonts and the ammunition data in data/bundle (for a first start
  where the wiki cannot be reached), both part of the source. Nothing is looked up during a build.
- The Rust release is the one named below; rustup installs it when it is not there.
- The linker, the C compiler (for the TLS library's C parts), the resource compiler (icon and
  version) and the libraries linked in are Microsoft's packages named below, downloaded into
  target/build-tools once and checked against their checksums. No Visual Studio or Windows SDK is
  needed, and an installed one is not used.
- Source paths compiled into the program (panic locations, debug information) are rewritten to
  neutral names, and the finished file is checked for the build machine's folders. The linker
  writes no time stamp, random identifier or record of the tools' build numbers.

It needs Python 3.11 or later, rustup (https://rustup.rs; its offer to install Visual Studio can be
declined), some 330 MB of downloads and 3 GB of disk space.

    python -I tools/build/package.py [--tag vX.Y.Z]   (on a tag in the workflow: that tag)

The downloads are Microsoft's, under its own terms: https://go.microsoft.com/fwlink/?LinkId=2179911
(Visual Studio Build Tools) and https://aka.ms/WinSDKLicenseURL (Windows SDK).
"""
import hashlib
import http.client
import os
import shutil
import struct
import subprocess
import sys
import time
import tomllib
import urllib.parse
import urllib.request
import zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
# The Rust release the program is built with; the workflow installs it.
TOOLCHAIN = "1.99.1"
# The C++ toolset (Visual Studio 2022 17.14's) and the Windows SDK, as Microsoft publishes them for
# its installer and on nuget.org: name, address, SHA-256 and, of the package's folders, the ones
# used and where they go under TOOLS.
MSVC = "14.44.35207"
WINDOWS_SDK = "10.0.26100.9457"
VS = "https://download.visualstudio.microsoft.com/download/pr/"
NUGET = "https://api.nuget.org/v3-flatcontainer/"
VC = {f"Contents/VC/Tools/MSVC/{MSVC}/{part}/": f"vc/{to}/" for part, to in (("bin/Hostx64/x64", "bin"), ("include", "include"), ("lib/x64", "lib"))}
PACKAGES = [
    ("Tools.HostX64.TargetX64.base", VS + "68398668-2749-47a9-a7be-0f777acfa4bf/fb0eb9097fcac86ae264917fa543aecb6ab88c6656f29d912de56bfde802c541/Microsoft.VC.14.44.17.14.Tools.HostX64.TargetX64.base.vsix",
     "fb0eb9097fcac86ae264917fa543aecb6ab88c6656f29d912de56bfde802c541", VC),
    ("Tools.HostX64.TargetX64.Res.base", VS + "68398668-2749-47a9-a7be-0f777acfa4bf/aa79883c5534acad5f506f66a6e4f40c0a1f89b6867c3733d82583c34d7f0b30/Microsoft.VC.14.44.17.14.Tools.HostX64.TargetX64.Res.base.enu.vsix",
     "aa79883c5534acad5f506f66a6e4f40c0a1f89b6867c3733d82583c34d7f0b30", VC),
    ("CRT.Headers.base", VS + "c610cd8c-801b-44b8-a80a-82cc382aeb43/852382a9aa73502b7849c1bcadfb603ba7175c4e8b60e6aba03c7de711d4ece5/Microsoft.VC.14.44.17.14.CRT.Headers.base.vsix",
     "852382a9aa73502b7849c1bcadfb603ba7175c4e8b60e6aba03c7de711d4ece5", VC),
    ("CRT.x64.Desktop.base", VS + "67cf767c-5e71-47c2-a54a-cd5631e28942/f01f701a7bcd9587a340898c851424f6a52bb913a70c185ff0d5bf0288c5831a/Microsoft.VC.14.44.17.14.CRT.x64.Desktop.base.vsix",
     "f01f701a7bcd9587a340898c851424f6a52bb913a70c185ff0d5bf0288c5831a", VC),
    ("CRT.x64.Store.base", VS + "67cf767c-5e71-47c2-a54a-cd5631e28942/9135b03c0df53c7a0aa9bef7230a1c2ff4263a0ee7baa7e419d034f484f6bb56/Microsoft.VC.14.44.17.14.CRT.x64.Store.base.vsix",
     "9135b03c0df53c7a0aa9bef7230a1c2ff4263a0ee7baa7e419d034f484f6bb56", VC),
    ("Windows SDK libraries", NUGET + f"microsoft.windows.sdk.cpp.x64/{WINDOWS_SDK}/microsoft.windows.sdk.cpp.x64.{WINDOWS_SDK}.nupkg",
     "52bd17c63d3b6d268f385c358f34d0eb595b9c1deb3273855abd2ec5c095d132", {"c/um/x64/": "sdk/um/", "c/ucrt/x64/": "sdk/ucrt/"}),
    ("Windows SDK headers and resource compiler", NUGET + f"microsoft.windows.sdk.cpp/{WINDOWS_SDK}/microsoft.windows.sdk.cpp.{WINDOWS_SDK}.nupkg",
     "1c8b332abba402808880ddba4d70e663f834ded44cf4771a2c191e9485e7cdcd", 
     {**{f"c/Include/10.0.26100.0/{part}/": f"sdk/include/{part}/" for part in ("ucrt", "um", "shared")}, "c/bin/10.0.26100.0/x64/": "sdk/bin/"}),
]
# A folder per set of packages, so that another set is never mixed with this one.
TOOLS = ROOT / "target" / "build-tools" / hashlib.sha256(repr(PACKAGES).encode()).hexdigest()[:12]
# Times a package's download is tried before giving up.
TRIES = 5
TARGET = ROOT / "target" / "release-gui"
DIST = ROOT / "dist"
NAME = "MTC-Calculator.exe"
FONTS = ROOT / "assets" / "fonts"
# The ammunition data the program carries: the wiki's as of the version (`update_data.py`).
DATA = ROOT / "data" / "bundle"


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def check_toolchain():
    """Has rustup use the release's Rust from here on, installing it when missing, and returns its
    version line."""
    os.environ["RUSTUP_TOOLCHAIN"] = TOOLCHAIN
    if shutil.which("rustup") and TOOLCHAIN not in subprocess.run(["rustup", "toolchain", "list"], capture_output=True, text=True, check=True).stdout:
        subprocess.run(["rustup", "toolchain", "install", TOOLCHAIN, "--profile", "minimal"], check=True)
    version = subprocess.run(["rustc", "--version"], capture_output=True, text=True, check=True).stdout.strip()
    if not version.startswith(f"rustc {TOOLCHAIN} "):
        sys.exit(f"{version}: the release is built with Rust {TOOLCHAIN}")
    return version


def download(name, url, checksum, archive):
    """Downloads a package unless it is there already; a connection that breaks is tried again."""
    if archive.is_file() and sha256(archive) == checksum:
        return
    for attempt in range(1, TRIES + 1):
        try:
            request = urllib.request.Request(url, headers={"User-Agent": "mtc-calc-build"})
            with urllib.request.urlopen(request, timeout=60) as response, open(archive, "wb") as f:
                shutil.copyfileobj(response, f, 1 << 20)
            break
        except (OSError, http.client.HTTPException) as error:
            if attempt == TRIES:
                sys.exit(f"{name}: not downloaded ({error}). Run the script again: what has arrived is kept.")
            print(f"  {name}: {error}; trying again", flush=True)
            time.sleep(2 * attempt)
    if sha256(archive) != checksum:
        archive.unlink()
        sys.exit(f"{url}: not the file this build is made with")


def fetch(package):
    """Downloads one of `PACKAGES`, checks it and unpacks the folders used."""
    name, url, checksum, folders = package
    archive = TOOLS / f"{checksum}.zip"
    download(name, url, checksum, archive)
    with zipfile.ZipFile(archive) as z:
        for member in z.infolist():
            path = urllib.parse.unquote(member.filename)
            for folder, to in folders.items():
                rest = path[len(folder):]
                # Libraries for other kinds of programs stand in folders of their own.
                if path.startswith(folder) and rest and not path.endswith("/") and not (to == "vc/lib/" and "/" in rest):
                    out = TOOLS / to / rest
                    out.parent.mkdir(parents=True, exist_ok=True)
                    out.write_bytes(z.read(member))
    print(f"  {name}", flush=True)


def build_tools():
    """The folder of the linker, compiler, headers and libraries in `PACKAGES`, fetched once."""
    done = TOOLS / ".complete"
    if not done.is_file():
        TOOLS.mkdir(parents=True, exist_ok=True)
        print("downloading the build tools from Microsoft (some 330 MB, once):")
        with ThreadPoolExecutor(4) as pool:
            list(pool.map(fetch, PACKAGES))
        for archive in TOOLS.glob("*.zip"):
            archive.unlink()
        done.write_text(MSVC + "\n", encoding="utf-8")
    return TOOLS


def link_environment():
    """The variables that have cargo, rustc and the C parts' build use the fetched tools only.
    Without those of a Visual Studio prompt (the last three) rustc looks for an installed Visual
    Studio by itself and, where there is one, links with that one's Windows libraries whatever LIB
    says: the same program, but with other bytes."""
    tools = build_tools()
    binaries = tools / "vc" / "bin"
    return {
        "PATH": os.pathsep.join([str(binaries), os.environ["PATH"]]),
        "LIB": os.pathsep.join(str(tools / d) for d in ("sdk/um", "sdk/ucrt", "vc/lib")),
        "INCLUDE": os.pathsep.join(str(tools / d) for d in ("vc/include", "sdk/include/ucrt", "sdk/include/um", "sdk/include/shared")),
        "CC_X86_64_PC_WINDOWS_MSVC": str(binaries / "cl.exe"),
        "CXX_X86_64_PC_WINDOWS_MSVC": str(binaries / "cl.exe"),
        "AR_X86_64_PC_WINDOWS_MSVC": str(binaries / "lib.exe"),
        "RC_X86_64_PC_WINDOWS_MSVC": str(tools / "sdk" / "bin" / "rc.exe"),
        "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER": str(binaries / "link.exe"),
        "VCINSTALLDIR": str(tools / "vc") + os.sep,
        "VSCMD_ARG_TGT_ARCH": "x64",
        "VCTOOLSVERSION": MSVC,
    }


def linker_version(exe):
    """The linker's version written in the PE header ("14.44")."""
    data = Path(exe).read_bytes()[:4096]
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    return f"{data[pe + 26]}.{data[pe + 27]}"


def program_version():
    return tomllib.loads((ROOT / "crates" / "mtc-hud" / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]


def subsystem(exe):
    """The PE header's subsystem: 2 a windowed program, 3 a console one."""
    data = Path(exe).read_bytes()[:4096]
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    return struct.unpack_from("<H", data, pe + 24 + 68)[0]


def build_folders():
    """(what, path) for the build machine's folders that must not end up in the program."""
    home = Path(os.environ["USERPROFILE"])
    cargo = Path(os.environ.get("CARGO_HOME", home / ".cargo"))
    sysroot = Path(subprocess.run(["rustc", "--print", "sysroot"], capture_output=True, text=True, check=True).stdout.strip())
    return [("the Rust toolchain", sysroot), ("the cargo folder", cargo), ("the source folder", ROOT), ("the Windows user folder", home)]


def leaks(exe, folders):
    data = Path(exe).read_bytes()
    found = []
    for what, folder in folders:
        # Whole paths; for the user folder its name too (the Windows account name).
        texts = {str(folder), str(folder).replace(chr(92), "/")} | ({folder.name} if what == "the Windows user folder" else set())
        for text in texts:
            if len(text) < 4:
                continue
            for encoded in (text.encode("utf-8"), text.encode("utf-16-le")):
                if encoded in data:
                    found.append(what)
    return sorted(set(found))


def build(bundle, out, folders):
    """Builds mtc-hud carrying the files in `bundle`, checks it and copies it to `out`."""
    # Longest first, so the toolchain inside the user folder maps to its own name.
    remaps = [("rust", folders[0][1]), ("cargo", folders[1][1]), ("mtc-calc", folders[2][1]), ("home", folders[3][1])]
    # /Brepro: no time stamp or random identifier. /EMITTOOLVERSIONINFO:NO: no record of the tools'
    # build numbers (the Rich header), which servicing updates of one toolset change.
    flags = [f"--remap-path-prefix={path}={name}" for name, path in remaps] + ["-Clink-arg=/Brepro", "-Clink-arg=/EMITTOOLVERSIONINFO:NO"]
    env = {name.upper(): value for name, value in os.environ.items()}
    env.update(link_environment())
    env.update(CARGO_ENCODED_RUSTFLAGS=chr(0x1F).join(flags), MTC_BUNDLE_DIR=str(bundle))
    env.pop("RUSTFLAGS", None)
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "mtc-hud", "--features", "gui,bundle", "--target-dir", str(TARGET)], cwd=ROOT, env=env, check=True)
    built = TARGET / "release" / "mtc-hud.exe"
    if subsystem(built) != 2:
        sys.exit(f"{built.name} still has a console window")
    found = leaks(built, folders)
    if found:
        sys.exit(f"{built.name} still names {', '.join(found)}")
    out.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(built, out)
    return out


def gather(bundle):
    """The fonts and the ammunition data from the source, laid out as the program's caches are.
    Returns (file, SHA-256) of the data."""
    if bundle.exists():
        shutil.rmtree(bundle)
    (bundle / "fonts").mkdir(parents=True)
    for font in sorted(FONTS.glob("*.ttf")):
        shutil.copyfile(font, bundle / "fonts" / font.name)
    (bundle / "data").mkdir()
    for file in sorted(DATA.glob("*.json")):
        shutil.copyfile(file, bundle / "data" / file.name)
    return [(f"data/{f.name}", sha256(f)) for f in sorted((bundle / "data").iterdir())]


def main():
    args = sys.argv[1:]
    tag = args[args.index("--tag") + 1] if "--tag" in args else (os.environ.get("GITHUB_REF_NAME") if os.environ.get("GITHUB_REF_TYPE") == "tag" else None)
    rustc = check_toolchain()
    version = program_version()
    if tag is not None and tag != f"v{version}":
        sys.exit(f"tag {tag} is not v{version}, the version in crates/mtc-hud/Cargo.toml")
    folders = build_folders()
    bundle = ROOT / "target" / "release-bundle"
    data = gather(bundle)
    out = build(bundle, DIST / NAME, folders)
    if linker_version(out) != ".".join(MSVC.split(".")[:2]):
        sys.exit(f"{out.name} was linked by MSVC {linker_version(out)}, not {MSVC}")
    digest = sha256(out)
    # Only named in the workflow's summary: a downloaded source folder has no git, nor needs it.
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True).stdout.strip() if shutil.which("git") else ""
    print(f"{out.relative_to(ROOT)}: {out.stat().st_size / 1e6:.1f} MB, no console window, no build machine folders, SHA-256 {digest}")
    for name, sha in data:
        print(f"  carries {name}: SHA-256 {sha}")
    print(f"  linked with MSVC {MSVC} and the Windows SDK {WINDOWS_SDK} libraries")
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        lines = [f"## MTC Calculator {version}", "", f"Commit `{commit or 'unknown'}`, {rustc}, MSVC {MSVC}, Windows SDK {WINDOWS_SDK} libraries", "", "| File | SHA-256 |", "|---|---|", f"| `{NAME}` | `{digest}` |"]
        lines += [f"| carried `{name}` | `{sha}` |" for name, sha in data]
        with open(summary, "a", encoding="utf-8") as f:
            f.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
