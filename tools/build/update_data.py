"""Brings the ammunition data the program carries (data/bundle) to the wiki's current state: run
before a version is released, so that it is part of the version's source. A build never downloads
it. The program itself refreshes its own copy from the wiki every day, whatever it carries.

    python -I tools/build/update_data.py
"""
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "data" / "bundle"

with tempfile.TemporaryDirectory() as cache:
    # The program's own download code, which also checks that the data reads.
    subprocess.run(["cargo", "run", "--release", "--locked", "-p", "mtc-ammo", "--example", "fetch_data"], cwd=ROOT, env=dict(os.environ, MTC_DATA_CACHE=cache), check=True)
    DATA.mkdir(parents=True, exist_ok=True)
    for name in ("shells.json", "artillery_weapons.json"):
        new = Path(cache, name).read_bytes()
        same = (DATA / name).is_file() and (DATA / name).read_bytes() == new
        shutil.copyfile(Path(cache, name), DATA / name)
        print(f"{name}: {len(new)} bytes, {'unchanged' if same else 'updated'}")
