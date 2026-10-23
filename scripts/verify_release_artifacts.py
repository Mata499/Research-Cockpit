#!/usr/bin/env python3
from __future__ import annotations

import argparse
import hashlib
import json
import re
from pathlib import Path
from project_schema import schema_version


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def is_absolute_or_drive_path(value: str) -> bool:
    if not value:
        return False
    candidate = value.replace("\\", "/")
    return candidate.startswith("/") or bool(re.match(r"^[A-Za-z]:/", candidate))


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify packaged G Research Cockpit release artifacts.")
    parser.add_argument("--project-root", default=str(Path(__file__).resolve().parents[1]))
    parser.add_argument("--release-dir", default="")
    args = parser.parse_args()

    root = Path(args.project_root).resolve()
    expected_schema = schema_version(root)
    package = json.loads((root / "package.json").read_text(encoding="utf-8"))
    tauri = json.loads((root / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8"))
    version = str(package.get("version", "")).strip()
    if not version:
        raise SystemExit("package.json does not contain a release version")

    release_dir = Path(args.release_dir).resolve() if args.release_dir else (root / "dist" / "release" / f"v{version}").resolve()
    manifest_path = release_dir / "release-manifest.json"
    sums_path = release_dir / "SHA256SUMS.txt"

    errors: list[str] = []
    if not release_dir.is_dir():
        errors.append(f"release directory not found: {release_dir}")
    if not manifest_path.is_file():
        errors.append(f"release manifest not found: {manifest_path}")
    if not sums_path.is_file():
        errors.append(f"SHA256SUMS.txt not found: {sums_path}")
    if errors:
        print("RELEASE ARTIFACT VERIFICATION FAILED")
        for error in errors:
            print(f"- {error}")
        return 1

    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8-sig"))
    except Exception as exc:
        print("RELEASE ARTIFACT VERIFICATION FAILED")
        print(f"- invalid release-manifest.json: {exc}")
        return 1

    expected_identifier = str(tauri.get("identifier", ""))
    if manifest.get("formatVersion") != 1:
        errors.append("release manifest formatVersion must be 1")
    if manifest.get("product") != "G Research Cockpit":
        errors.append("release manifest product is invalid")
    if str(manifest.get("version", "")) != version:
        errors.append(f"release manifest version mismatch: {manifest.get('version')!r} != {version!r}")
    if manifest.get("schemaVersion") != expected_schema:
        errors.append(f"release manifest schemaVersion must be {expected_schema}")
    if str(manifest.get("bundleIdentifier", "")) != expected_identifier:
        errors.append("release manifest bundleIdentifier does not match tauri.conf.json")
    if "sourceRoot" in manifest:
        errors.append("release manifest must not expose the local absolute sourceRoot")

    artifacts = manifest.get("artifacts")
    if not isinstance(artifacts, list) or not artifacts:
        errors.append("release manifest must contain at least one artifact")
        artifacts = []

    names: set[str] = set()
    expected_sum_lines: list[str] = []
    installer_count = 0
    for item in artifacts:
        if not isinstance(item, dict):
            errors.append("release manifest contains a non-object artifact entry")
            continue
        name = str(item.get("file", "")).strip()
        source_relative = str(item.get("sourceRelativePath", "")).strip()
        declared_sha = str(item.get("sha256", "")).lower().strip()
        declared_size = item.get("sizeBytes")
        if not name or Path(name).name != name:
            errors.append(f"invalid release artifact file name: {name!r}")
            continue
        if name in names:
            errors.append(f"duplicate release artifact name: {name}")
            continue
        names.add(name)
        if is_absolute_or_drive_path(source_relative):
            errors.append(f"artifact sourceRelativePath must be relative: {source_relative}")
        path = release_dir / name
        if not path.is_file():
            errors.append(f"release artifact missing: {name}")
            continue
        actual_size = path.stat().st_size
        if actual_size <= 0:
            errors.append(f"release artifact is empty: {name}")
        if not isinstance(declared_size, int) or declared_size != actual_size:
            errors.append(f"release artifact size mismatch: {name}")
        actual_sha = sha256_file(path)
        if declared_sha != actual_sha:
            errors.append(f"release artifact SHA-256 mismatch: {name}")
        expected_sum_lines.append(f"{actual_sha}  {name}")
        if path.suffix.lower() in {".exe", ".msi"}:
            installer_count += 1

    if installer_count == 0:
        errors.append("no Windows installer artifact (.exe or .msi) was packaged")

    actual_sum_lines = [line.strip() for line in sums_path.read_text(encoding="utf-8-sig").splitlines() if line.strip()]
    if actual_sum_lines != expected_sum_lines:
        errors.append("SHA256SUMS.txt does not exactly match release-manifest.json and packaged files")

    allowed_files = names | {"release-manifest.json", "SHA256SUMS.txt"}
    unexpected = sorted(path.name for path in release_dir.iterdir() if path.is_file() and path.name not in allowed_files)
    if unexpected:
        errors.append("release directory contains files not declared in the manifest: " + ", ".join(unexpected))

    if errors:
        print("RELEASE ARTIFACT VERIFICATION FAILED")
        for error in errors:
            print(f"- {error}")
        return 1

    print("RELEASE ARTIFACT VERIFICATION PASSED")
    print(f"- Version: {version}")
    print(f"- Schema: {expected_schema}")
    print(f"- Bundle identifier: {expected_identifier}")
    print(f"- Release directory: {release_dir}")
    print(f"- Artifacts: {len(artifacts)}")
    print(f"- Windows installers: {installer_count}")
    print("- SHA-256 manifest: verified")
    print("- Local absolute source path exposure: none")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
