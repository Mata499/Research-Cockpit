"""Regression tests for shared schema and installer-manifest validation."""
from __future__ import annotations

import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from project_schema import schema_version


class SchemaVersionTests(unittest.TestCase):
    def make_project(self, root: Path, version: int, numbers: list[int]) -> None:
        source = root / "src-tauri/src/db/mod.rs"
        source.parent.mkdir(parents=True)
        source.write_text(f"pub const LATEST_SCHEMA_VERSION: i64 = {version};\n", encoding="utf-8")
        migrations = root / "src-tauri/migrations"
        migrations.mkdir()
        for number in numbers:
            (migrations / f"{number:03d}_fixture.sql").write_text("-- fixture\n", encoding="utf-8")

    def test_reads_the_specified_projects_version(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.make_project(root, 2, [1, 2])
            self.assertEqual(schema_version(root), 2)

    def test_rejects_gaps_and_migrations_beyond_the_runtime(self) -> None:
        for declared, numbers in [(3, [1, 3]), (2, [1, 2, 3])]:
            with self.subTest(declared=declared, numbers=numbers), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                self.make_project(root, declared, numbers)
                with self.assertRaisesRegex(ValueError, "does not match runtime schema"):
                    schema_version(root)

    def test_release_verifier_uses_target_project_and_rejects_stale_manifest(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.make_project(root, 2, [1, 2])
            (root / "package.json").write_text(json.dumps({"version": "1.1.0"}), encoding="utf-8")
            (root / "src-tauri/tauri.conf.json").write_text(json.dumps({"identifier": "com.example.fixture"}), encoding="utf-8")
            release = root / "release"
            release.mkdir()
            installer = release / "fixture.exe"
            installer.write_bytes(b"Test fixture only. Never execute.")
            digest = hashlib.sha256(installer.read_bytes()).hexdigest()
            manifest = {"formatVersion": 1, "product": "G Research Cockpit", "version": "1.1.0", "schemaVersion": 2, "bundleIdentifier": "com.example.fixture", "artifacts": [{"file": installer.name, "sourceRelativePath": "nsis/fixture.exe", "sizeBytes": installer.stat().st_size, "sha256": digest}]}
            (release / "SHA256SUMS.txt").write_text(f"{digest}  {installer.name}\n", encoding="utf-8")
            command = [sys.executable, str(Path(__file__).with_name("verify_release_artifacts.py")), "--project-root", str(root), "--release-dir", str(release)]
            for version, expected in [(2, 0), (34, 1)]:
                manifest["schemaVersion"] = version
                (release / "release-manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
                result = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", check=False)
                self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
                if expected == 0:
                    self.assertIn("Schema: 2", result.stdout)
                else:
                    self.assertIn("schemaVersion must be 2", result.stdout)


if __name__ == "__main__":
    unittest.main()
