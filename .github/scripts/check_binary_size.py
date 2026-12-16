# Gap: inspects the uncompressed xpd/xpd.exe member inside a built .whl zip against a byte ceiling; stat and hk check-added-large-files only measure the outer archive.
# Upstream: https://github.com/PyO3/maturin
"""Print the size of the xpd binary, and fail when it grows past a ceiling.

The first argument is the binary, or a wheel that holds it. With `--max-bytes`, the binary is
at most that many bytes.

Usage: check_binary_size.py BINARY_OR_WHEEL [--max-bytes N]
"""

import argparse
import sys
import zipfile
from pathlib import Path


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
    size = len(binary_bytes(args.binary))
    errors = []
    if args.max_bytes is not None and size > args.max_bytes:
        errors.append(f"the binary has {size} bytes, the ceiling is {args.max_bytes}")
    for error in errors:
        print(f"binary size: {error}", file=sys.stderr)
    print(f"binary size: {size} bytes, {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
