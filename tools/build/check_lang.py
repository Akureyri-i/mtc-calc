"""Checks the interface language files in crates/mtc-overlay/lang/ against en.json: each is a JSON
object of key to text with its own `language.name`; a key en.json does not have, or a text whose
placeholders ({0}, {1}...) are not the English text's, is an error. A key a translation lacks is
listed and allowed: the program shows the English text there.

    python -I tools/build/check_lang.py
"""
import json
import re
import sys
from pathlib import Path

LANG = Path(__file__).resolve().parents[2] / "crates" / "mtc-overlay" / "lang"
PLACEHOLDER = re.compile(r"\{\d+\}")


def load(path):
    try:
        table = json.loads(path.read_text(encoding="utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as e:
        return None, f"{path.name}: not a UTF-8 JSON file ({e})"
    if not isinstance(table, dict) or not all(isinstance(k, str) and isinstance(v, str) for k, v in table.items()):
        return None, f"{path.name}: not an object of key to text"
    return table, None


def main():
    english, error = load(LANG / "en.json")
    if error:
        sys.exit(error)
    errors = []
    for path in sorted(LANG.glob("*.json")):
        if path.name == "en.json":
            continue
        table, error = load(path)
        if error:
            errors.append(error)
            continue
        if not table.get("language.name"):
            errors.append(f"{path.name}: no language.name")
        for key in sorted(set(table) - set(english)):
            errors.append(f"{path.name}: {key} is not a key of en.json")
        for key in sorted(set(table) & set(english)):
            if sorted(PLACEHOLDER.findall(table[key])) != sorted(PLACEHOLDER.findall(english[key])):
                errors.append(f"{path.name}: {key} has placeholders {PLACEHOLDER.findall(table[key])}, en.json {PLACEHOLDER.findall(english[key])}")
        missing = sorted(set(english) - set(table))
        print(f"{path.name}: {len(table)} of {len(english)} keys" + (f"; shown in English: {', '.join(missing)}" if missing else ""))
    for e in errors:
        print(f"ERROR {e}")
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
