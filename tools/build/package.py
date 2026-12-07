"""Builds the release program dist/MTC-Calculator.exe: mtc-hud with the `gui` feature (no console
window) and the `bundle` feature. It carries the fonts in assets/fonts, and the wiki's ammunition
data and the weapon table built from it, downloaded during the build by the program's own code
(mtc-ammo's `fetch_data` example). Map files are downloaded by the program on first use.

The release workflow (.github/workflows/release.yml) runs this on a version tag. It runs the same
on any Windows machine with the Rust version below and Visual Studio's C++ build tools. It links
in a developer prompt's environment with the MSVC toolset below where installed (required in the
workflow) and with the Windows SDK import libraries of the pinned NuGet package below, downloaded
into target/, so the installed SDK does not matter; with another toolset the program works the
same, but its bytes differ from the release's.

Source paths compiled into the program (panic locations, debug information) are rewritten to
neutral names, and the finished file is checked for the build machine's folders. The linker
writes no time stamp, random identifier or record of the tools' build numbers (the PDB's
identifier is derived from the program's contents): the same commit, data, toolset and libraries
build the same bytes.

    python -I tools/build/package.py [--tag vX.Y.Z]   (on a tag in the workflow: that tag)
"""
import functools
import hashlib
import io
import os
import shutil
import struct
import subprocess
import sys
import tomllib
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
# The Rust release the program is built with; the workflow installs it.
TOOLCHAIN = "1.99.1"
# The C++ toolset the release is linked with (Visual Studio 2022 17.14's).
MSVC = "14.44.35207"
# The Windows SDK import libraries it is linked with: Microsoft's NuGet package of them, the same
# on every machine whatever SDK is installed there.
WINDOWS_SDK = "10.0.26100.9457"
WINDOWS_SDK_SHA256 = "52bd17c63d3b6d268f385c358f34d0eb595b9c1deb3273855abd2ec5c095d132"
TARGET = ROOT / "target" / "release-gui"
DIST = ROOT / "dist"
NAME = "MTC-Calculator.exe"
FONTS = ROOT / "assets" / "fonts"
# What the ammunition data download leaves in the data cache that the program carries.
DATA = ["shells.json", "artillery_weapons.json"]


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def check_toolchain():
    version = subprocess.run(["rustc", "--version"], capture_output=True, text=True, check=True).stdout.strip()
    if not version.startswith(f"rustc {TOOLCHAIN} "):
        sys.exit(f"{version}: the release is built with Rust {TOOLCHAIN}")
    return version


def windows_sdk_libs():
    """The pinned Windows SDK's x64 import library folders, downloaded once into target/ and
    checked against their checksum."""
    folder = ROOT / "target" / "windows-sdk" / WINDOWS_SDK
    done = folder / ".complete"
    if not done.is_file():
        url = f"https://api.nuget.org/v3-flatcontainer/microsoft.windows.sdk.cpp.x64/{WINDOWS_SDK}/microsoft.windows.sdk.cpp.x64.{WINDOWS_SDK}.nupkg"
        print(f"downloading the Windows SDK {WINDOWS_SDK} libraries from nuget.org...")
        request = urllib.request.Request(url, headers={"User-Agent": "mtc-calc-build"})
        with urllib.request.urlopen(request, timeout=300) as response:
            package = response.read()
        if hashlib.sha256(package).hexdigest() != WINDOWS_SDK_SHA256:
            sys.exit(f"{url}: not the package this build is pinned to")
        if folder.exists():
            shutil.rmtree(folder)
        with zipfile.ZipFile(io.BytesIO(package)) as z:
            z.extractall(folder)
        done.write_text(WINDOWS_SDK_SHA256 + "\n", encoding="utf-8")
    return [folder / "c" / "um" / "x64", folder / "c" / "ucrt" / "x64"]


@functools.cache
def link_environment():
    """The variables of a Visual Studio developer prompt for x64, with the toolset `MSVC` where
    installed (else Visual Studio's default one) and the pinned Windows SDK's libraries searched
    first, and the toolset's version. rustc links with the prompt's tools when these are set."""
    vswhere = Path(os.environ.get("ProgramFiles(x86)", "C:/Program Files (x86)")) / "Microsoft Visual Studio" / "Installer" / "vswhere.exe"
    found = subprocess.run([str(vswhere), "-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath"], capture_output=True, text=True).stdout.strip() if vswhere.is_file() else ""
    if not found:
        sys.exit("Visual Studio's C++ build tools not found")
    vcvars = Path(found) / "VC" / "Auxiliary" / "Build" / "vcvarsall.bat"
    pinned = f" -vcvars_ver={MSVC}" if (Path(found) / "VC" / "Tools" / "MSVC" / MSVC).is_dir() else ""
    listing = subprocess.run(f'cmd /s /c ""{vcvars}" x64{pinned} >nul && set"', capture_output=True, text=True, check=True).stdout
    env = {}
    for line in listing.splitlines():
        name, sep, value = line.partition("=")
        if sep and name:
            env[name.upper()] = value
    if not env.get("VCTOOLSVERSION"):
        sys.exit(f"{vcvars} gave no toolset")
    env["LIB"] = os.pathsep.join([*map(str, windows_sdk_libs()), env.get("LIB", "")])
    return env, env["VCTOOLSVERSION"].strip()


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
    env.update(link_environment()[0])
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
    """The fonts from the repository and the ammunition data downloaded now, laid out as the
    program's caches are. Returns (file, SHA-256) of the downloaded data."""
    if bundle.exists():
        shutil.rmtree(bundle)
    (bundle / "fonts").mkdir(parents=True)
    for font in sorted(FONTS.glob("*.ttf")):
        shutil.copyfile(font, bundle / "fonts" / font.name)
    cache = bundle.parent / f"{bundle.name}-download"
    if cache.exists():
        shutil.rmtree(cache)
    cache.mkdir(parents=True)
    subprocess.run(["cargo", "run", "--release", "--locked", "-p", "mtc-ammo", "--example", "fetch_data"], cwd=ROOT, env=dict(os.environ, MTC_DATA_CACHE=str(cache)), check=True)
    (bundle / "data").mkdir()
    for name in DATA:
        shutil.copyfile(cache / name, bundle / "data" / name)
    shutil.rmtree(cache)
    return [(f"data/{name}", sha256(bundle / "data" / name)) for name in DATA]


def main():
    args = sys.argv[1:]
    tag = args[args.index("--tag") + 1] if "--tag" in args else (os.environ.get("GITHUB_REF_NAME") if os.environ.get("GITHUB_REF_TYPE") == "tag" else None)
    rustc = check_toolchain()
    toolset = link_environment()[1]
    release_build = os.environ.get("GITHUB_ACTIONS") == "true"
    if release_build and toolset != MSVC:
        sys.exit(f"C++ toolset MSVC {toolset}: the release is linked with MSVC {MSVC}")
    version = program_version()
    if tag is not None and tag != f"v{version}":
        sys.exit(f"tag {tag} is not v{version}, the version in crates/mtc-hud/Cargo.toml")
    folders = build_folders()
    bundle = ROOT / "target" / "release-bundle"
    data = gather(bundle)
    out = build(bundle, DIST / NAME, folders)
    linker = linker_version(out)
    if release_build and linker != ".".join(MSVC.split(".")[:2]):
        sys.exit(f"{out.name} was linked by MSVC {linker}, not {MSVC}")
    digest = sha256(out)
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True).stdout.strip() or "unknown"
    print(f"{out.relative_to(ROOT)}: {out.stat().st_size / 1e6:.1f} MB, no console window, no build machine folders, SHA-256 {digest}")
    for name, sha in data:
        print(f"  carries {name}: SHA-256 {sha}")
    print(f"  linked with MSVC {toolset} (linker {linker}) and the Windows SDK {WINDOWS_SDK} libraries")
    if toolset != MSVC:
        print(f"  the release is linked with MSVC {MSVC}: the program works the same, its checksum differs from the release's")
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        lines = [f"## MTC Calculator {version}", "", f"Commit `{commit}`, {rustc}, MSVC {toolset}, Windows SDK {WINDOWS_SDK} libraries", "", "| File | SHA-256 |", "|---|---|", f"| `{NAME}` | `{digest}` |"]
        lines += [f"| carried `{name}` (downloaded during the build) | `{sha}` |" for name, sha in data]
        with open(summary, "a", encoding="utf-8") as f:
            f.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
