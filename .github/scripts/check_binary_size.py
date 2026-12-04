"""Fail when the xpd binary embeds data it should not, or grows past a ceiling.

`xpd` carries the specialized ManimGX index compressed, and inflates it on first use. A
plain `include_str!` of `indexes/specialized/manimgx.json` adds 8 MB, and two of them added
16 MB before this check. The first argument is the binary, or a wheel that holds it.

- The binary holds no run of the raw JSON.
- With `--max-bytes`, the binary is at most that many bytes.

Usage: check_binary_size.py BINARY_OR_WHEEL [--max-bytes N]
"""

# ruff: noqa: INP001, T201

import argparse
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MANIMGX = ROOT / "indexes/specialized/manimgx.json"
PROBES = 4


def binary_bytes(path: Path) -> bytes:
    if path.suffix != ".whl":
        return path.read_bytes()
    with zipfile.ZipFile(path) as wheel:
        names = [n for n in wheel.namelist() if n.rsplit("/", 1)[-1] in {"xpd", "xpd.exe"}]
        if len(names) != 1:
            sys.exit(f"binary size: {path} holds {len(names)} xpd binaries, expected 1")
        return wheel.read(names[0])


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--max-bytes", type=int)
    args = parser.parse_args()
    binary = binary_bytes(args.binary)
    raw = MANIMGX.read_bytes()
    step = len(raw) // (PROBES + 1)
    probes = [raw[step * n : step * n + 256] for n in range(1, PROBES + 1)]
    errors = []
    embedded = sum(binary.count(probe) for probe in probes)
    if embedded:
        errors.append(f"{embedded} runs of the raw {MANIMGX.name} are embedded")
    if args.max_bytes is not None and len(binary) > args.max_bytes:
        errors.append(f"the binary has {len(binary)} bytes, the ceiling is {args.max_bytes}")
    for error in errors:
        print(f"binary size: {error}", file=sys.stderr)
    print(f"binary size: {len(binary)} bytes, {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
