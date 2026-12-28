#!/usr/bin/env python3
"""Validate release archive names and write a SHA-256 checksum manifest."""

from __future__ import annotations

import argparse
import hashlib
import re
import sys
from pathlib import Path

VERSION_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$")
ARCHIVES = (
    "yom-v{version}-linux-x86_64.tar.gz",
    "yom-v{version}-windows-x86_64.zip",
)


def digest(path: Path) -> str:
    value = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            value.update(chunk)
    return value.hexdigest()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dist", required=True, type=Path, help="directory holding release archives")
    parser.add_argument("--version", required=True, help="release version, for example 0.1.0-alpha.1")
    parser.add_argument("--output", required=True, type=Path, help="path of SHA256SUMS.txt")
    args = parser.parse_args(argv)
    if not VERSION_RE.fullmatch(args.version):
        raise SystemExit(f"checksums.py: invalid release version: {args.version!r}")
    dist = args.dist.resolve()
    expected = [name.format(version=args.version) for name in ARCHIVES]
    missing = [name for name in expected if not (dist / name).is_file()]
    if missing:
        raise SystemExit(f"checksums.py: missing release archive(s): {', '.join(missing)}")
    lines: list[str] = []
    for name in expected:
        path = dist / name
        if path.stat().st_size == 0:
            raise SystemExit(f"checksums.py: empty release archive: {name}")
        line = f"{digest(path)}  {name}\n"
        lines.append(line)
        print(line, end="")
    output = args.output
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text("".join(lines), encoding="utf-8", newline="\n")
    print(f"checksum_manifest={output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
