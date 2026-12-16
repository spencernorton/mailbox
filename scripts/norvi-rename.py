#!/usr/bin/env python3
"""Gives staged desktop and metainfo files the Norvi build's name.

    scripts/norvi-rename.py <name> <forms.tsv> <file>...

Does to each line what mailrs_domain::brand::rename does at run time: the
inflected forms in forms.tsv first, each only where it ends a word, then
every plain "Penguin Mail". A line naming the authors keeps upstream's name.
"""
import re
import sys

UPSTREAM = "Penguin Mail"


def main():
    name, table, files = sys.argv[1], sys.argv[2], sys.argv[3:]
    pairs = [
        line.split("\t", 1)
        for line in open(table, encoding="utf-8").read().splitlines()
        if line and not line.startswith("#") and "\t" in line
    ]
    # Not followed by a letter or a digit, as Rust's char::is_alphanumeric.
    forms = [(re.compile(re.escape(old) + r"(?![^\W_])"), new) for old, new in pairs]

    def rename(line):
        if UPSTREAM not in line or "authors" in line:
            return line
        for pattern, new in forms:
            line = pattern.sub(lambda _: new, line)
        return line.replace(UPSTREAM, name)

    for path in files:
        with open(path, encoding="utf-8") as f:
            lines = f.read().split("\n")
        with open(path, "w", encoding="utf-8") as f:
            f.write("\n".join(rename(line) for line in lines))


if __name__ == "__main__":
    main()
