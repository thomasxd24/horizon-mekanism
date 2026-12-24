#!/usr/bin/env python3
"""Counts the statuses in docs/PARITY.md's tables, per section and in total.

Run after changing a row's status; `--write` puts the counts into PARITY.md (its summary and each
section's `Counts:` line) and the README's table.
A row's status is the first table cell (after the first two) that starts with one of the four marks.
"""
import pathlib
import re
import sys

MARKS = ["✅", "🟡", "⛔", "🚫"]


def write(root, found):
    """The counts of `found` into PARITY.md and README.md."""
    doc = root / "docs/PARITY.md"
    name, out = None, []
    for line in doc.read_text(encoding="utf-8").split("\n"):
        if line.startswith("## "):
            name = line[3:].strip()
        elif line.startswith("Counts: ") and name in found:
            line = "Counts: " + " · ".join(f"{m} {found[name][m]}" for m in MARKS)
        elif line.startswith("| Now |"):
            line = "| Now | " + " | ".join(str(sum(c[m] for c in found.values())) for m in MARKS) + " |"
        out.append(line)
    doc.write_text("\n".join(out), encoding="utf-8")
    readme = root / "README.md"
    total = [sum(c[m] for c in found.values()) for m in MARKS]
    text = re.sub(r"(\| :---: \| :---: \| :---: \| :---: \| :---: \|\n)\|[^\n]*\|", lambda m: m[1] + "| " + " | ".join(map(str, [*total, sum(total)])) + " |", readme.read_text(encoding="utf-8"), count=1)
    readme.write_text(text, encoding="utf-8")


def counts(text):
    sections = {}
    name = None
    for line in text.splitlines():
        if line.startswith("## "):
            name = line[3:].strip()
            sections[name] = dict.fromkeys(MARKS, 0)
            continue
        if name in (None, "Summary") or not line.startswith("|") or set(line) <= set("|-: "):
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        for cell in cells[2:]:
            mark = next((m for m in MARKS if cell.startswith(m)), None)
            if mark:
                sections[name][mark] += 1
                break
    return {k: v for k, v in sections.items() if sum(v.values())}


def main():
    root = pathlib.Path(__file__).parent.parent
    args = [a for a in sys.argv[1:] if a != "--write"]
    path = pathlib.Path(args[0] if args else root / "docs" / "PARITY.md")
    if "--write" in sys.argv:
        write(root, counts(path.read_text(encoding="utf-8")))
    total = dict.fromkeys(MARKS, 0)
    for name, c in counts(path.read_text()).items():
        print(f"{name[:60]:60} " + " ".join(f"{m} {c[m]:3}" for m in MARKS))
        for m in MARKS:
            total[m] += c[m]
    print("Total: " + " · ".join(f"{m} {total[m]}" for m in MARKS))


if __name__ == "__main__":
    main()
