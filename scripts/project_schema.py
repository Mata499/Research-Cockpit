"""Read the runtime's schema version and validate its migration file sequence."""
from __future__ import annotations

import argparse
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def schema_version(root: Path = ROOT) -> int:
    source = (root / "src-tauri/src/db/mod.rs").read_text(encoding="utf-8")
    declared = re.findall(r"^pub const LATEST_SCHEMA_VERSION: i64 = (\d+);$", source, re.MULTILINE)
    if len(declared) != 1:
        raise ValueError("db/mod.rs must declare exactly one public LATEST_SCHEMA_VERSION")
    version = int(declared[0])
    files = sorted((root / "src-tauri/migrations").glob("*.sql"))
    numbers = []
    for file in files:
        match = re.fullmatch(r"(\d{3})_.+\.sql", file.name)
        if not match:
            raise ValueError(f"Invalid migration file name: {file.name}")
        numbers.append(int(match[1]))
    if numbers != list(range(1, version + 1)):
        raise ValueError(f"Migration sequence {numbers} does not match runtime schema 1..{version}")
    return version


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--project-root", type=Path, default=ROOT)
    args = parser.parse_args()
    print(schema_version(args.project_root.resolve()))
