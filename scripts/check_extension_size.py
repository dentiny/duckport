#!/usr/bin/env python3
"""Keep release packages installable by DuckDB's built-in HTTP client."""

import argparse
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("extension", type=Path)
    parser.add_argument("--configuration", default="Release")
    args = parser.parse_args()
    if args.configuration != "Release":
        return

    # Match extension-upload-single.sh: gzip's default level and no file header.
    # Count the stream without holding the compressed package in memory.
    with args.extension.open("rb") as extension:
        with subprocess.Popen(
            ["gzip", "-n", "-c"], stdin=extension, stdout=subprocess.PIPE
        ) as compressor:
            compressed_size = 0
            while chunk := compressor.stdout.read(1024 * 1024):
                compressed_size += len(chunk)
            if compressor.wait() != 0:
                sys.exit("gzip failed while checking the extension package size")

    # Community signing replaces the final 256 zero bytes with a signature.
    # Reserve 1 KiB for the resulting increase in compressed size.
    download_limit = 100 * 1024 * 1024
    signature_reserve = 1024
    print(f"{args.extension.name}: gzip package is {compressed_size:,} bytes")
    if compressed_size + signature_reserve >= download_limit:
        sys.exit(
            f"DuckPort package must stay below {download_limit:,} bytes "
            f"including {signature_reserve:,} bytes reserved for signing; "
            "DuckDB's built-in HTTP client cannot download larger packages"
        )


if __name__ == "__main__":
    main()
