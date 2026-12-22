#!/usr/bin/env python3
"""Counts the statuses in docs/PARITY.md's tables, per section and in total.

Run after changing a row's status, and copy the totals into the summary at the top of PARITY.md.
A row's status is the first table cell (after the first two) that starts with one of the four marks.
"""
import pathlib
import sys

MARKS = ["✅", "🟡", "⛔", "🚫"]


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
    path = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else pathlib.Path(__file__).parent.parent / "docs" / "PARITY.md")
    total = dict.fromkeys(MARKS, 0)
    for name, c in counts(path.read_text()).items():
        print(f"{name[:60]:60} " + " ".join(f"{m} {c[m]:3}" for m in MARKS))
        for m in MARKS:
            total[m] += c[m]
    print("Total: " + " · ".join(f"{m} {total[m]}" for m in MARKS))


if __name__ == "__main__":
    main()
