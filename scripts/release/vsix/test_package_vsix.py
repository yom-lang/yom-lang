#!/usr/bin/env python3
"""Tests for the provisional VSIX packager (DX.04 early scope).

Run from the repository root:

    python3 -B scripts/release/vsix/test_package_vsix.py
    python3 -B -m unittest discover -s scripts/release/vsix -v

These tests exercise the packager end to end on synthetic extension
trees plus the real P3.24 tree: a clean reproducible build, and the
negative fixtures from DX.04 (missing grammar, missing entry point,
mismatched version, tampered artifact). They prove packaging and
verification behaviour only; they do not install the VSIX in VS Code
(that is DX.05) and must not be run as a substitute for it.
"""

from __future__ import annotations

import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "package_vsix.py"
REPO_ROOT = Path(__file__).resolve().parents[3]
SOURCE_SHA = "a" * 40
REAL_SOURCE_SHA = "b" * 40

PACKAGE_JSON = {
    "name": "yom",
    "displayName": "Yom",
    "description": "Test Yom language support.",
    "version": "0.1.0",
    "publisher": "yom-language",
    "engines": {"vscode": "^1.85.0"},
    "categories": ["Programming Languages"],
    "keywords": ["yom", "language"],
    "main": "./src/extension.js",
    "activationEvents": ["onLanguage:yom"],
    "capabilities": {
        "untrustedWorkspaces": {
            "supported": True,
            "description": "Language features only; CLI disabled while untrusted.",
        }
    },
    "contributes": {
        "languages": [
            {
                "id": "yom",
                "aliases": ["Yom", "yom"],
                "extensions": [".yom"],
                "configuration": "./language-configuration.json",
            }
        ],
        "grammars": [
            {
                "language": "yom",
                "scopeName": "source.yom",
                "path": "./syntaxes/yom.tmLanguage.json",
            }
        ],
        "snippets": [{"language": "yom", "path": "./snippets/yom.json"}],
        "commands": [
            {"command": "yom.check", "title": "Yom: Check File"},
            {"command": "yom.run", "title": "Yom: Run File"},
            {"command": "yom.build", "title": "Yom: Build File"},
            {"command": "yom.test", "title": "Yom: Test File"},
        ],
        "configuration": {
            "title": "Yom",
            "properties": {
                "yom.cliPath": {
                    "type": "string",
                    "default": "",
                    "scope": "machine",
                    "description": "Path to the yom executable.",
                }
            },
        },
    },
}

FIXTURE_FILES = {
    "package.json": json.dumps(PACKAGE_JSON, indent=2) + "\n",
    "README.md": "# Yom (fixture)\n\nFixture readme.\n",
    "language-configuration.json": json.dumps(
        {"comments": {"lineComment": "#"}, "brackets": [["(", ")"]]}
    )
    + "\n",
    "syntaxes/yom.tmLanguage.json": json.dumps(
        {"scopeName": "source.yom", "patterns": [{"name": "keyword.control.yom", "match": "\\bfn\\b"}]}
    )
    + "\n",
    "snippets/yom.json": json.dumps(
        {"Print": {"prefix": "print", "body": ["print($0)"]}}
    )
    + "\n",
    "src/extension.js": (
        "'use strict';\n"
        "const vscode = require('vscode');\n"
        "const lib = require('./lib');\n"
        "module.exports = { activate: () => lib.SCHEMA_VERSION };\n"
    ),
    "src/lib.js": (
        "'use strict';\n"
        "const SCHEMA_VERSION = 1;\n"
        "module.exports = { SCHEMA_VERSION };\n"
    ),
    # Everything below must never be packaged.
    "tests/evil.js": "require('./does-not-exist');\n",
    "tests/static_smoke.py": "# test tooling\n",
    ".vscode/settings.json": "{}\n",
    "src/notes.py": "# not runtime javascript\n",
}


def write_fixture_tree(root: Path) -> Path:
    ext_dir = root / "editors" / "vscode"
    for relative, content in FIXTURE_FILES.items():
        path = ext_dir / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8", newline="\n")
    return ext_dir


def run_packager(*args: str) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "-B", str(SCRIPT), *args],
        capture_output=True,
        text=True,
        check=False,
    )


def build(
    repo: Path,
    output_dir: Path,
    *extra: str,
    source_sha: str | None = SOURCE_SHA,
) -> subprocess.CompletedProcess:
    args = [
        "build",
        "--repo",
        str(repo),
        "--output-dir",
        str(output_dir),
    ]
    if source_sha is not None:
        args.extend(["--source-sha", source_sha])
    args.extend(extra)
    return run_packager(*args)


def zip_entries(vsix_path: Path) -> dict[str, bytes]:
    with zipfile.ZipFile(vsix_path) as archive:
        return {name: archive.read(name) for name in archive.namelist()}


def rewrite_vsix(source: Path, destination: Path, replacements: dict[str, bytes]) -> None:
    entries = zip_entries(source)
    entries.update(replacements)
    destination.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(destination, mode="w", compression=zipfile.ZIP_STORED) as archive:
        for name in sorted(entries):
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_STORED
            info.create_system = 0
            info.external_attr = 0o600 << 16
            archive.writestr(info, entries[name])


class PackageVsixTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.base = Path(self.temporary.name)
        self.repo = self.base / "repo"
        self.ext_dir = write_fixture_tree(self.repo)
        self.out = self.base / "dist"

    def build_ok(self, output_dir: Path | None = None, **kwargs) -> subprocess.CompletedProcess:
        result = build(self.repo, output_dir or self.out, **kwargs)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result

    def verify(self, vsix: Path, *extra: str) -> subprocess.CompletedProcess:
        return run_packager("verify", "--repo", str(self.repo), "--vsix", str(vsix), *extra)

    def test_sidecar_metadata_and_workspace_version_must_match(self) -> None:
        cargo = self.repo / "Cargo.toml"
        cargo.write_text('[workspace.package]\nversion = "0.1.0"\n', encoding="utf-8")
        self.build_ok()
        vsix = self.out / "yom-0.1.0.vsix"
        sidecar = self.out / "yom-0.1.0.contents.json"
        original = sidecar.read_text(encoding="utf-8")
        for block, key, value in [
            ("listing", "description", "different"),
            ("cli", "bundled", True),
            ("cli", "diagnostic_schema_version", True),
            ("vsix", "compression", "deflated"),
            (None, "publication", "published"),
        ]:
            with self.subTest(block=block, key=key):
                contents = json.loads(original)
                target = contents[block] if block else contents
                target[key] = value
                sidecar.write_text(json.dumps(contents), encoding="utf-8")
                self.assertNotEqual(self.verify(vsix, "--contents", str(sidecar)).returncode, 0)
        sidecar.write_text(original, encoding="utf-8")
        self.assertEqual(self.verify(vsix, "--contents", str(sidecar)).returncode, 0)
        cargo.write_text('[workspace.package]\nversion = "0.2.0"\n', encoding="utf-8")
        self.assertNotEqual(self.verify(vsix, "--contents", str(sidecar)).returncode, 0)

    def test_clean_build_is_reproducible_and_excludes_test_tooling(self) -> None:
        self.build_ok()
        second = self.base / "dist-second"
        self.build_ok(second)

        vsix = self.out / "yom-0.1.0.vsix"
        self.assertTrue(vsix.is_file())
        self.assertEqual(
            vsix.read_bytes(),
            (second / "yom-0.1.0.vsix").read_bytes(),
            "two builds of the same tree must be byte-identical",
        )

        entries = zip_entries(vsix)
        for expected in [
            "[Content_Types].xml",
            "extension.vsixmanifest",
            "extension/package.json",
            "extension/README.md",
            "extension/language-configuration.json",
            "extension/syntaxes/yom.tmLanguage.json",
            "extension/snippets/yom.json",
            "extension/src/extension.js",
            "extension/src/lib.js",
        ]:
            self.assertIn(expected, entries)
        for name in entries:
            self.assertFalse(name.startswith("extension/tests/"), name)
            self.assertFalse(name.startswith("extension/.vscode/"), name)
            self.assertFalse(name.endswith(".py"), name)

        digest = hashlib.sha256(vsix.read_bytes()).hexdigest()
        checksum_text = (self.out / "SHA256SUMS.txt").read_text(encoding="utf-8")
        self.assertEqual(checksum_text, f"{digest}  yom-0.1.0.vsix\n")

        contents = json.loads(
            (self.out / "yom-0.1.0.contents.json").read_text(encoding="utf-8")
        )
        self.assertEqual(contents["source_sha"], SOURCE_SHA)
        self.assertEqual(contents["vsix"]["sha256"], digest)
        self.assertEqual(contents["extension"]["version"], "0.1.0")
        self.assertEqual(contents["cli"]["diagnostic_schema_version"], 1)
        self.assertEqual(
            [entry["path"] for entry in contents["files"]],
            sorted(entries),
        )

    def test_verify_accepts_good_artifact_with_exact_sha_and_version(self) -> None:
        self.build_ok()
        vsix = self.out / "yom-0.1.0.vsix"
        result = self.verify(
            vsix,
            "--contents",
            str(self.out / "yom-0.1.0.contents.json"),
            "--checksum",
            str(self.out / "SHA256SUMS.txt"),
            "--source-sha",
            SOURCE_SHA,
            "--expected-version",
            "0.1.0",
            "--expected-publisher",
            "yom-language",
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        digest = hashlib.sha256(vsix.read_bytes()).hexdigest()
        self.assertIn(f"sha256={digest}", result.stdout)
        self.assertIn(f"source_sha={SOURCE_SHA}", result.stdout)

    def test_missing_grammar_fails(self) -> None:
        (self.ext_dir / "syntaxes" / "yom.tmLanguage.json").unlink()
        result = build(self.repo, self.out)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("yom.tmLanguage.json", result.stdout + result.stderr)
        self.assertEqual(list(self.out.glob("*.vsix")), [])

    def test_missing_entry_point_fails(self) -> None:
        (self.ext_dir / "src" / "extension.js").unlink()
        result = build(self.repo, self.out)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("extension.js", result.stdout + result.stderr)
        self.assertEqual(list(self.out.glob("*.vsix")), [])

    def test_missing_readme_fails(self) -> None:
        (self.ext_dir / "README.md").unlink()
        result = build(self.repo, self.out)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("README.md", result.stdout + result.stderr)

    def test_mismatched_expected_version_fails(self) -> None:
        result = build(self.repo, self.out, "--expected-version", "9.9.9")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("9.9.9", result.stdout + result.stderr)
        self.assertEqual(list(self.out.glob("*.vsix")), [])

    def test_source_sha_required_unless_explicitly_unrecorded(self) -> None:
        result = build(self.repo, self.out, source_sha=None)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("--source-sha", result.stdout + result.stderr)

        preview_out = self.base / "preview"
        result = build(
            self.repo,
            preview_out,
            "--allow-unrecorded-source",
            source_sha=None,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        contents = json.loads(
            (preview_out / "yom-0.1.0.contents.json").read_text(encoding="utf-8")
        )
        self.assertIsNone(contents["source_sha"])

    def test_invalid_source_sha_fails(self) -> None:
        result = build(self.repo, self.out, source_sha="not-a-sha")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(list(self.out.glob("*.vsix")), [])

    def test_declared_dependency_fails(self) -> None:
        package_path = self.ext_dir / "package.json"
        package = json.loads(package_path.read_text(encoding="utf-8"))
        package["dependencies"] = {"left-pad": "1.0.0"}
        package_path.write_text(json.dumps(package, indent=2) + "\n", encoding="utf-8")
        result = build(self.repo, self.out)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("dependency-free", result.stdout + result.stderr)

    def test_unpackaged_relative_require_fails(self) -> None:
        entry = self.ext_dir / "src" / "extension.js"
        entry.write_text(
            entry.read_text(encoding="utf-8") + "require('./missing');\n",
            encoding="utf-8",
        )
        result = build(self.repo, self.out)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("./missing", result.stdout + result.stderr)

    def test_tampered_vsix_fails_verification(self) -> None:
        self.build_ok()
        vsix = self.out / "yom-0.1.0.vsix"
        entries = zip_entries(vsix)
        tampered_package = json.loads(entries["extension/package.json"].decode("utf-8"))
        tampered_package["version"] = "9.9.9"
        tampered_dir = self.base / "tampered"
        tampered = tampered_dir / "yom-0.1.0.vsix"
        rewrite_vsix(
            vsix,
            tampered,
            {
                "extension/package.json": (
                    json.dumps(tampered_package, indent=2) + "\n"
                ).encode("utf-8")
            },
        )

        structural = self.verify(tampered)
        self.assertNotEqual(structural.returncode, 0, structural.stdout)

        with_artifacts = self.verify(
            tampered,
            "--contents",
            str(self.out / "yom-0.1.0.contents.json"),
            "--checksum",
            str(self.out / "SHA256SUMS.txt"),
        )
        self.assertNotEqual(with_artifacts.returncode, 0, with_artifacts.stdout)

    def test_tampered_checksum_fails_verification(self) -> None:
        self.build_ok()
        vsix = self.out / "yom-0.1.0.vsix"
        checksum_path = self.base / "SHA256SUMS.txt"
        digest = hashlib.sha256(vsix.read_bytes()).hexdigest()
        flipped = ("0" if digest[0] != "0" else "1") + digest[1:]
        checksum_path.write_text(f"{flipped}  yom-0.1.0.vsix\n", encoding="utf-8")
        result = self.verify(vsix, "--checksum", str(checksum_path))
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_real_extension_tree_builds_and_verifies(self) -> None:
        if not (REPO_ROOT / "editors" / "vscode" / "package.json").is_file():
            self.skipTest("real extension tree not present next to the packager tests")
        real_out = self.base / "real-dist"
        result = build(
            REPO_ROOT,
            real_out,
            source_sha=REAL_SOURCE_SHA,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        candidates = sorted(real_out.glob("*.vsix"))
        self.assertEqual(len(candidates), 1)
        entries = zip_entries(candidates[0])
        for expected in [
            "extension/package.json",
            "extension/README.md",
            "extension/language-configuration.json",
            "extension/syntaxes/yom.tmLanguage.json",
            "extension/snippets/yom.json",
            "extension/src/extension.js",
            "extension/src/lib.js",
        ]:
            self.assertIn(expected, entries)
        for name in entries:
            self.assertFalse(name.startswith("extension/tests/"), name)
            self.assertFalse(name.endswith((".py", ".sh", ".map")), name)

        # DX.10: the dependency-free LSP stdio client is runtime
        # code and must ship in the VSIX (src/**/*.js allowlist).
        self.assertIn("extension/src/lsp.js", entries)
        real_package = json.loads(entries["extension/package.json"].decode("utf-8"))
        stem = f"{real_package['name']}-{real_package['version']}"
        verified = run_packager(
            "verify", "--repo", str(REPO_ROOT), "--vsix", str(candidates[0]),
            "--contents",
            str(real_out / f"{stem}.contents.json"),
            "--checksum",
            str(real_out / "SHA256SUMS.txt"),
            "--source-sha",
            REAL_SOURCE_SHA,
            "--expected-version",
            str(real_package["version"]),
            "--expected-publisher",
            str(real_package["publisher"]),
        )
        self.assertEqual(verified.returncode, 0, verified.stdout + verified.stderr)


if __name__ == "__main__":
    unittest.main()
