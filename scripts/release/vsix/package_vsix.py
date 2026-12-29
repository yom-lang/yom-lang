#!/usr/bin/env python3
"""Build and verify a provisional, sideloadable Yom VSIX.

DX.04 early scope. The packager is standard-library only (no npm, no
`vsce`, no network) so packaging a given source tree is reproducible:
zip entries are written stored (uncompressed), sorted by name, with a
fixed 1980-01-01 timestamp, so the bytes do not depend on zlib versions
or host filesystem metadata. The extension payload is small, so the
size cost of storing is immaterial.

The VSIX layout produced here is the ordinary OPC layout VS Code
accepts for `--install-extension <file>.vsix`:

    [Content_Types].xml
    extension.vsixmanifest
    extension/package.json
    extension/README.md
    extension/language-configuration.json
    extension/syntaxes/yom.tmLanguage.json
    extension/snippets/yom.json
    extension/src/*.js
    ... any other file referenced from package.json contributions

`extension.vsixmanifest` and `[Content_Types].xml` are generated from
`package.json`; nothing about publisher identity or licensing is
invented. This packager never publishes anything. Real installation in
VS Code is the DX.05 acceptance step, not a claim made here.

Build inputs are selected by allowlist: the package manifest, README,
the declared entry point, every file referenced from `contributes`
(`path`/`configuration` values), an optional icon/license file when
present in the extension tree, and `src/**/*.js`. Test tooling and
local settings under `editors/vscode/tests/` or `.vscode/` are never
selected, because they are not reachable from that allowlist. The
`verify` subcommand re-checks a produced artifact fail-closed:
manifest identity, engines, assets, content types, entry integrity,
the checksum file and the contents manifest must all agree.

Outputs (build): `<name>-<version>.vsix`, `SHA256SUMS.txt` (one line,
the repository's existing checksum-manifest convention) and
`<name>-<version>.contents.json` (per-file inventory with SHA-256 of
every zip entry, the VSIX SHA-256, the exact source commit SHA and
draft-listing fields copied from `package.json`).

Requires Python 3.11+ for the full sidecar (the GitHub workflow pins
3.11); on older interpreters the optional Cargo workspace version is
recorded as null instead of failing.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import posixpath
import re
import sys
import zipfile
from pathlib import Path, PurePosixPath
from typing import NoReturn
from xml.etree import ElementTree as ET
from xml.sax.saxutils import escape, quoteattr

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11: workspace version becomes null.
    tomllib = None  # type: ignore[assignment]

VERSION_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$")
NAME_RE = re.compile(r"^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$")
SOURCE_SHA_RE = re.compile(r"^[0-9a-fA-F]{40}$")
CHECKSUM_LINE_RE = re.compile(r"^([0-9a-f]{64})  (\S+)$")
MIN_VERSION_RE = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+")
REQUIRE_RE = re.compile(r"require\(\s*(['\"])([^'\"]+)\1\s*\)")
SCHEMA_VERSION_RE = re.compile(r"\bSCHEMA_VERSION\s*=\s*([0-9]+)")

FIXED_ZIP_DATE = (1980, 1, 1, 0, 0, 0)
MAX_FILE_BYTES = 16 * 1024 * 1024
MAX_TOTAL_BYTES = 64 * 1024 * 1024
CONTENTS_FORMAT = "yom-vsix-contents-v1"
ROOT_ENTRIES = {"extension.vsixmanifest", "[Content_Types].xml"}
CONTENT_TYPES = {
    "json": "application/json",
    "md": "text/markdown",
    "markdown": "text/markdown",
    "js": "application/javascript",
    "png": "image/png",
    "txt": "text/plain",
    "xml": "text/xml",
    "vsixmanifest": "text/xml",
}
EXCLUDED_SUFFIXES = {".py", ".sh", ".map", ".vsix"}
EXCLUDED_PARTS = {"tests", ".vscode", "node_modules", ".git"}
EXCLUDED_NAMES = {".vscodeignore", "package-lock.json", "yarn.lock"}
LICENSE_CANDIDATES = ("LICENSE.md", "LICENSE.txt", "LICENSE")
TEXT_SUFFIXES = {".json", ".md", ".markdown", ".js", ".txt"}
REQUIRED_COMMANDS = {"yom.check", "yom.run", "yom.build", "yom.test"}
NODE_BUILTINS = {
    "assert", "buffer", "child_process", "cluster", "console", "constants",
    "crypto", "dgram", "dns", "domain", "events", "fs", "http", "http2",
    "https", "inspector", "module", "net", "os", "path", "perf_hooks",
    "process", "punycode", "querystring", "readline", "repl", "stream",
    "string_decoder", "sys", "test", "timers", "tls", "tty", "url", "util",
    "v8", "vm", "worker_threads", "zlib",
}
MANIFEST_ASSET = "Microsoft.VisualStudio.Code.Manifest"
DETAILS_ASSET = "Microsoft.VisualStudio.Code.Content.Details"
LICENSE_ASSET = "Microsoft.VisualStudio.Code.Content.License"
ICON_ASSET = "Microsoft.VisualStudio.Code.Icon"
ENGINE_PROPERTY = "Microsoft.VisualStudio.Code.Engine"
INSTALLATION_TARGET_ID = "Microsoft.VisualStudio.Code"


def fail(message: str) -> NoReturn:
    raise SystemExit(f"package_vsix.py: {message}")


def digest_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def normalize_rel_path(value: object, what: str) -> str:
    """Return a clean POSIX relative path or fail closed."""
    if not isinstance(value, str) or value == "":
        fail(f"{what} must be a non-empty relative path string")
    if "\\" in value or "\0" in value:
        fail(f"{what} must use '/' separators and contain no backslash: {value!r}")
    if value.startswith("/") or re.match(r"^[A-Za-z]:", value):
        fail(f"{what} must be relative, not absolute: {value!r}")
    parts = [part for part in PurePosixPath(value).parts if part not in (".", "")]
    if not parts or any(part == ".." for part in parts):
        fail(f"{what} must stay inside the extension directory: {value!r}")
    return "/".join(parts)


def check_not_excluded(internal: str) -> None:
    parts = internal.split("/")
    if any(part in EXCLUDED_PARTS for part in parts):
        fail(f"refusing to package excluded path: {internal}")
    name = parts[-1]
    if name in EXCLUDED_NAMES:
        fail(f"refusing to package excluded file: {internal}")
    suffix = PurePosixPath(name).suffix.lower()
    if suffix in EXCLUDED_SUFFIXES:
        fail(f"refusing to package test/tooling file type {suffix}: {internal}")


def collect_referenced_paths(node: object, found: set[str]) -> None:
    """Collect contributed file paths (`path`/`configuration` string values)."""
    if isinstance(node, dict):
        for key, value in node.items():
            if key in {"path", "configuration"} and isinstance(value, str):
                # Codicons ("$(...)") and VS Code variables ("${...}") are
                # not files; anything else claiming to be a path must exist.
                if value.startswith("$") or "${" in value:
                    continue
                found.add(normalize_rel_path(value, f"contributes.{key}"))
            else:
                collect_referenced_paths(value, found)
    elif isinstance(node, list):
        for item in node:
            collect_referenced_paths(item, found)


def license_internal(internal: set[str]) -> str | None:
    for candidate in LICENSE_CANDIDATES:
        if candidate in internal:
            return candidate
    return None


def expected_assets(info: dict, internal: set[str]) -> list[tuple[str, str]]:
    assets = [(MANIFEST_ASSET, "extension/package.json")]
    if "README.md" in internal:
        assets.append((DETAILS_ASSET, "extension/README.md"))
    license_name = license_internal(internal)
    if license_name is not None:
        assets.append((LICENSE_ASSET, f"extension/{license_name}"))
    if info.get("icon_internal"):
        assets.append((ICON_ASSET, f"extension/{info['icon_internal']}"))
    return assets


def validate_package(pkg: object, available_internal: set[str]) -> dict:
    """Validate package.json against the files that will be packaged."""
    if not isinstance(pkg, dict):
        fail("package.json top level must be a JSON object")
    if pkg.get("dependencies") or pkg.get("devDependencies"):
        fail(
            "extension must remain dependency-free: package.json declares "
            "dependencies/devDependencies"
        )

    def required_string(key: str) -> str:
        value = pkg.get(key)
        if not isinstance(value, str) or value.strip() == "":
            fail(f"package.json is missing required string field: {key}")
        return value

    name = required_string("name")
    publisher = required_string("publisher")
    version = required_string("version")
    description = required_string("description")
    if not NAME_RE.fullmatch(name):
        fail(f"package.json name is not a valid extension id: {name!r}")
    if not NAME_RE.fullmatch(publisher):
        fail(f"package.json publisher is not a valid publisher id: {publisher!r}")
    if not VERSION_RE.fullmatch(version):
        fail(f"package.json version is not a valid VSIX version: {version!r}")

    display_name_raw = pkg.get("displayName", name)
    if not isinstance(display_name_raw, str) or display_name_raw.strip() == "":
        fail("package.json displayName must be a non-empty string when present")
    display_name = display_name_raw

    categories_raw = pkg.get("categories", [])
    if not isinstance(categories_raw, list) or not all(
        isinstance(item, str) and item.strip() for item in categories_raw
    ):
        fail("package.json categories must be a list of non-empty strings")
    keywords_raw = pkg.get("keywords", [])
    if not isinstance(keywords_raw, list) or not all(
        isinstance(item, str) and item.strip() for item in keywords_raw
    ):
        fail("package.json keywords must be a list of non-empty strings")

    engines = pkg.get("engines")
    if not isinstance(engines, dict):
        fail("package.json must declare engines.vscode")
    engines_vscode = engines.get("vscode")
    if not isinstance(engines_vscode, str) or engines_vscode.strip() == "":
        fail("package.json must declare a non-empty engines.vscode range")
    min_match = MIN_VERSION_RE.search(engines_vscode)
    if min_match is None:
        fail(f"cannot derive a minimum VS Code version from engines.vscode: {engines_vscode!r}")
    min_vscode_version = min_match.group(0)

    main_internal = normalize_rel_path(pkg.get("main"), "package.json main")
    if main_internal not in available_internal:
        fail(f"missing entry point declared by package.json main: {main_internal}")

    icon_internal = None
    if pkg.get("icon") is not None:
        icon_internal = normalize_rel_path(pkg.get("icon"), "package.json icon")
        if PurePosixPath(icon_internal).suffix.lower() != ".png":
            fail(f"package.json icon must be a PNG file: {icon_internal}")
        if icon_internal not in available_internal:
            fail(f"missing icon declared by package.json: {icon_internal}")

    contributes = pkg.get("contributes")
    if not isinstance(contributes, dict):
        fail("package.json must declare contributes (language, grammar, commands)")

    languages = contributes.get("languages")
    if not isinstance(languages, list) or not languages:
        fail("package.json must contribute at least one language")
    has_yom_language = any(
        isinstance(language, dict)
        and language.get("id") == "yom"
        and ".yom" in (language.get("extensions") or [])
        for language in languages
    )
    if not has_yom_language:
        fail("package.json must contribute language id 'yom' bound to .yom files")

    grammars = contributes.get("grammars")
    if not isinstance(grammars, list) or not grammars:
        fail("package.json must contribute a TextMate grammar")
    has_yom_grammar = any(
        isinstance(grammar, dict) and grammar.get("scopeName") == "source.yom"
        for grammar in grammars
    )
    if not has_yom_grammar:
        fail("package.json must contribute a grammar with scopeName source.yom")

    commands = contributes.get("commands")
    if not isinstance(commands, list) or not commands:
        fail("package.json must contribute commands")
    command_ids: list[str] = []
    for command in commands:
        if not isinstance(command, dict) or not isinstance(command.get("command"), str):
            fail("every contributed command must declare a command id")
        command_ids.append(command["command"])
    if len(command_ids) != len(set(command_ids)):
        fail("package.json contributes duplicate command ids")
    missing_commands = sorted(REQUIRED_COMMANDS - set(command_ids))
    if missing_commands:
        fail(f"package.json is missing required command(s): {', '.join(missing_commands)}")

    configuration = contributes.get("configuration")
    properties = configuration.get("properties") if isinstance(configuration, dict) else None
    if not isinstance(properties, dict) or "yom.cliPath" not in properties:
        fail("package.json must keep the yom.cliPath setting (stable interface)")

    activation = pkg.get("activationEvents")
    if not isinstance(activation, list) or "onLanguage:yom" not in activation:
        fail("package.json must activate onLanguage:yom")

    trust = None
    capabilities = pkg.get("capabilities")
    if isinstance(capabilities, dict):
        trust = capabilities.get("untrustedWorkspaces")
    if not (isinstance(trust, dict) and trust.get("supported") is True):
        fail("package.json must explicitly support Restricted Mode language features")

    referenced: set[str] = set()
    collect_referenced_paths(contributes, referenced)
    for internal in sorted(referenced):
        if internal not in available_internal:
            fail(f"missing contributed file referenced by package.json: {internal}")

    return {
        "name": name,
        "publisher": publisher,
        "version": version,
        "display_name": display_name,
        "description": description,
        "categories": list(categories_raw),
        "keywords": list(keywords_raw),
        "engines_vscode": engines_vscode,
        "min_vscode_version": min_vscode_version,
        "main_internal": main_internal,
        "icon_internal": icon_internal,
    }


def check_js_requires(entries: dict[str, bytes]) -> None:
    """Fail closed on unresolved relative requires or external dependencies."""
    for arc in sorted(entries):
        if not arc.endswith(".js"):
            continue
        text = entries[arc].decode("utf-8")
        for match in REQUIRE_RE.finditer(text):
            spec = match.group(2)
            if spec == "vscode":
                continue
            if spec.startswith("."):
                joined = posixpath.normpath(posixpath.join(posixpath.dirname(arc), spec))
                candidates = (joined, joined + ".js", joined + "/index.js")
                if not any(candidate in entries for candidate in candidates):
                    fail(f"{arc} requires a module that is not packaged: {spec!r}")
                continue
            if spec.startswith("/") or "\\" in spec or re.match(r"^[A-Za-z]:", spec):
                fail(f"{arc} uses an absolute require, which is not portable: {spec!r}")
            bare = spec[len("node:"):] if spec.startswith("node:") else spec
            if bare.split("/", 1)[0] in NODE_BUILTINS:
                continue
            fail(
                f"{arc} requires an external dependency, but the extension "
                f"must remain dependency-free: {spec!r}"
            )


def collect_payload(repo: Path) -> tuple[dict, dict[str, bytes], dict]:
    ext_dir = repo / "editors" / "vscode"
    if not ext_dir.is_dir():
        fail(f"missing extension directory: {ext_dir}")
    pkg_path = ext_dir / "package.json"
    if not pkg_path.is_file():
        fail(f"missing extension manifest: {pkg_path}")
    try:
        pkg = json.loads(pkg_path.read_bytes().decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        fail(f"package.json is not valid UTF-8 JSON: {error}")
    if not isinstance(pkg, dict):
        fail("package.json top level must be a JSON object")

    if not isinstance(pkg.get("main"), str):
        fail("package.json main entry point is required")

    candidates: set[str] = {"package.json", "README.md"}
    candidates.add(normalize_rel_path(pkg["main"], "package.json main"))
    if isinstance(pkg.get("browser"), str):
        candidates.add(normalize_rel_path(pkg["browser"], "package.json browser"))
    if pkg.get("icon") is not None:
        candidates.add(normalize_rel_path(pkg["icon"], "package.json icon"))
    for license_name in LICENSE_CANDIDATES:
        if (ext_dir / license_name).is_file():
            candidates.add(license_name)
            break
    referenced: set[str] = set()
    if isinstance(pkg.get("contributes"), dict):
        collect_referenced_paths(pkg["contributes"], referenced)
    candidates.update(referenced)

    src_dir = ext_dir / "src"
    if not src_dir.is_dir():
        fail(f"missing extension source directory: {src_dir}")
    for source in sorted(src_dir.rglob("*.js")):
        if source.is_file():
            candidates.add(source.relative_to(ext_dir).as_posix())

    ext_resolved = ext_dir.resolve()
    entries: dict[str, bytes] = {}
    for internal in sorted(candidates):
        check_not_excluded(internal)
        source = ext_dir.joinpath(*internal.split("/"))
        if not source.is_file():
            fail(f"missing package input: editors/vscode/{internal}")
        resolved = source.resolve()
        if not resolved.is_relative_to(ext_resolved):
            fail(f"package input escapes the extension directory: {internal}")
        data = source.read_bytes()
        if len(data) > MAX_FILE_BYTES:
            fail(f"package input is unexpectedly large: {internal}")
        suffix = PurePosixPath(internal).suffix.lower()
        if suffix in TEXT_SUFFIXES or "/" not in internal:
            try:
                data.decode("utf-8")
            except UnicodeDecodeError as error:
                fail(f"package input is not valid UTF-8 text: {internal} ({error})")
        arc = f"extension/{internal}"
        try:
            arc.encode("ascii")
        except UnicodeEncodeError:
            fail(f"package entry path must be ASCII for a portable VSIX: {internal}")
        entries[arc] = data

    available_internal = {arc[len("extension/"):] for arc in entries}
    info = validate_package(pkg, available_internal)
    check_js_requires(entries)
    return pkg, entries, info


def generated_manifest(info: dict, internal: set[str]) -> bytes:
    lines = [
        '<?xml version="1.0" encoding="utf-8"?>',
        '<PackageManifest Version="2.0.0" '
        'xmlns="http://schemas.microsoft.com/vsx/manifest/2011" '
        'xmlns:d="http://schemas.microsoft.com/vsx/manifest/2016">',
        "  <Metadata>",
        f"    <Identity Language=\"en-US\" Id={quoteattr(info['name'])} "
        f"Version={quoteattr(info['version'])} Publisher={quoteattr(info['publisher'])} />",
        f"    <DisplayName>{escape(info['display_name'])}</DisplayName>",
        f"    <Description xml:space=\"preserve\">{escape(info['description'])}</Description>",
    ]
    if info["categories"]:
        lines.append(f"    <Categories>{escape(', '.join(info['categories']))}</Categories>")
    if info["keywords"]:
        lines.append(f"    <Tags>{escape(';'.join(info['keywords']))}</Tags>")
    target_version = "[{}, )".format(info["min_vscode_version"])
    lines.extend(
        [
            "    <Properties>",
            f"      <Property Id={quoteattr(ENGINE_PROPERTY)} "
            f"Value={quoteattr(info['engines_vscode'])} />",
            "    </Properties>",
            "  </Metadata>",
            "  <Installation>",
            f"    <InstallationTarget Id={quoteattr(INSTALLATION_TARGET_ID)} "
            f"Version={quoteattr(target_version)} />",
            "  </Installation>",
            "  <Dependencies />",
            "  <Assets>",
        ]
    )
    for asset_type, asset_path in expected_assets(info, internal):
        lines.append(
            f"    <Asset Type={quoteattr(asset_type)} Path={quoteattr(asset_path)} "
            'Addressable="true" />'
        )
    lines.extend(["  </Assets>", "</PackageManifest>"])
    return ("\n".join(lines) + "\n").encode("utf-8")


def generated_content_types(arcs: list[str]) -> bytes:
    defaults: dict[str, str] = {}
    overrides: list[str] = []
    for arc in arcs:
        if arc == "[Content_Types].xml":
            continue
        name = arc.rsplit("/", 1)[-1]
        if "." not in name:
            overrides.append(arc)
            continue
        suffix = name.rsplit(".", 1)[-1].lower()
        if suffix not in CONTENT_TYPES:
            fail(f"unsupported file extension for VSIX content types: .{suffix} ({arc})")
        defaults[suffix] = CONTENT_TYPES[suffix]
    lines = [
        '<?xml version="1.0" encoding="utf-8"?>',
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">',
    ]
    for suffix in sorted(defaults):
        lines.append(
            f'  <Default Extension={quoteattr(suffix)} '
            f"ContentType={quoteattr(defaults[suffix])} />"
        )
    for arc in sorted(overrides):
        lines.append(
            f'  <Override PartName={quoteattr("/" + arc)} '
            'ContentType="text/plain" />'
        )
    lines.append("</Types>")
    return ("\n".join(lines) + "\n").encode("utf-8")


def build_zip_bytes(entries: dict[str, bytes]) -> bytes:
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, mode="w", compression=zipfile.ZIP_STORED) as archive:
        for arc in sorted(entries):
            info = zipfile.ZipInfo(arc, date_time=FIXED_ZIP_DATE)
            info.compress_type = zipfile.ZIP_STORED
            info.create_system = 0
            # Pinned explicitly: the value writestr would otherwise supply
            # is an implementation detail we do not want drifting.
            info.external_attr = 0o600 << 16
            archive.writestr(info, entries[arc])
    return buffer.getvalue()


def workspace_cli_version(repo: Path) -> str | None:
    cargo_toml = repo / "Cargo.toml"
    if not cargo_toml.is_file():
        return None
    if tomllib is None:
        return None
    try:
        parsed = tomllib.loads(cargo_toml.read_text(encoding="utf-8"))
        version = parsed["workspace"]["package"]["version"]
    except Exception as error:  # malformed present Cargo.toml must not be silent
        fail(f"could not read workspace version from Cargo.toml: {error}")
    if not isinstance(version, str):
        fail("Cargo.toml workspace package version must be a string")
    return version


def diagnostic_schema_version(entries: dict[str, bytes]) -> int | None:
    found: set[int] = set()
    for arc, data in sorted(entries.items()):
        if arc.endswith(".js"):
            found.update(int(value) for value in SCHEMA_VERSION_RE.findall(data.decode("utf-8")))
    if len(found) > 1:
        fail(f"packaged sources disagree on SCHEMA_VERSION: {sorted(found)}")
    if found:
        return next(iter(found))
    return None


def write_atomic(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + ".tmp")
    try:
        temporary.write_bytes(data)
        temporary.replace(path)
    except OSError as error:
        try:
            temporary.unlink()
        except OSError:
            pass
        fail(f"could not write {path}: {error}")


def normalize_source_sha(value: str | None, *, required: bool, allow_unrecorded: bool) -> str | None:
    if value is None:
        if required and not allow_unrecorded:
            fail(
                "exact source SHA is required: pass --source-sha <commit> "
                "(or --allow-unrecorded-source for a local preview only)"
            )
        return None
    if not SOURCE_SHA_RE.fullmatch(value):
        fail(f"source SHA must be a 40-character git commit SHA: {value!r}")
    return value.lower()


def build_command(args: argparse.Namespace) -> int:
    source_sha = normalize_source_sha(
        args.source_sha,
        required=True,
        allow_unrecorded=args.allow_unrecorded_source,
    )
    repo = args.repo.resolve()
    _pkg, entries, info = collect_payload(repo)
    if args.expected_version is not None and args.expected_version != info["version"]:
        fail(
            f"expected version {args.expected_version!r} does not match "
            f"package.json version {info['version']!r}"
        )

    entries["extension.vsixmanifest"] = generated_manifest(
        info, {arc[len("extension/"):] for arc in entries}
    )
    entries["[Content_Types].xml"] = generated_content_types(sorted(entries))
    if sum(len(data) for data in entries.values()) > MAX_TOTAL_BYTES:
        fail("packaged content exceeds the provisional size limit")

    zip_bytes = build_zip_bytes(entries)
    sha256 = digest_bytes(zip_bytes)
    vsix_name = f"{info['name']}-{info['version']}.vsix"
    contents_name = f"{info['name']}-{info['version']}.contents.json"
    schema_version = diagnostic_schema_version(entries)

    contents = {
        "format": CONTENTS_FORMAT,
        "status": "provisional",
        "publication": (
            "none: personal sideload preview only; "
            "not a Marketplace or publisher release"
        ),
        "source_sha": source_sha,
        "extension": {
            "name": info["name"],
            "publisher": info["publisher"],
            "version": info["version"],
            "display_name": info["display_name"],
            "engines": {"vscode": info["engines_vscode"]},
        },
        "cli": {
            "bundled": False,
            "workspace_version": workspace_cli_version(repo),
            "diagnostic_schema_version": schema_version,
        },
        "listing": {
            "display_name": info["display_name"],
            "description": info["description"],
            "categories": info["categories"],
            "tags": info["keywords"],
        },
        "vsix": {
            "file": vsix_name,
            "sha256": sha256,
            "size": len(zip_bytes),
            "compression": "stored",
        },
        "files": [
            {"path": arc, "sha256": digest_bytes(entries[arc]), "size": len(entries[arc])}
            for arc in sorted(entries)
        ],
    }

    output_dir = args.output_dir.resolve()
    write_atomic(output_dir / vsix_name, zip_bytes)
    write_atomic(
        output_dir / "SHA256SUMS.txt",
        f"{sha256}  {vsix_name}\n".encode("utf-8"),
    )
    write_atomic(
        output_dir / contents_name,
        (json.dumps(contents, indent=2, sort_keys=True) + "\n").encode("utf-8"),
    )

    print(f"vsix={output_dir / vsix_name}")
    print(f"size={len(zip_bytes)}")
    print(f"sha256={sha256}")
    print(f"checksum_manifest={output_dir / 'SHA256SUMS.txt'}")
    print(f"contents_manifest={output_dir / contents_name}")
    print(f"extension={info['publisher']}.{info['name']}@{info['version']}")
    print(f"source_sha={source_sha if source_sha is not None else 'unrecorded'}")
    if source_sha is None:
        print(
            "warning: source SHA unrecorded; provisional local preview only",
            file=sys.stderr,
        )
    if schema_version is None:
        print(
            "warning: no SCHEMA_VERSION found in packaged sources; "
            "CLI compatibility recorded as unknown",
            file=sys.stderr,
        )
    return 0


def local_name(tag: str) -> str:
    return tag.rsplit("}", 1)[-1]


def parse_xml(data: bytes, what: str) -> ET.Element:
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError as error:
        fail(f"{what} is not valid UTF-8: {error}")
    if "<!DOCTYPE" in text or "<!ENTITY" in text:
        fail(f"{what} must not contain a DOCTYPE declaration")
    try:
        return ET.fromstring(data)
    except ET.ParseError as error:
        fail(f"{what} is not well-formed XML: {error}")


def elements_by_local(root: ET.Element, name: str) -> list[ET.Element]:
    return [element for element in root.iter() if local_name(element.tag) == name]


def exactly_one(root: ET.Element, name: str, what: str) -> ET.Element:
    found = elements_by_local(root, name)
    if len(found) != 1:
        fail(f"{what} must contain exactly one {name} element, found {len(found)}")
    return found[0]


def verify_manifest(entries: dict[str, bytes], info: dict) -> None:
    root = parse_xml(entries["extension.vsixmanifest"], "extension.vsixmanifest")
    if local_name(root.tag) != "PackageManifest":
        fail("extension.vsixmanifest root element must be PackageManifest")

    identity = exactly_one(root, "Identity", "extension.vsixmanifest")
    identity_expected = {
        "Id": info["name"],
        "Version": info["version"],
        "Publisher": info["publisher"],
    }
    for attribute, expected_value in identity_expected.items():
        actual_value = identity.get(attribute)
        if actual_value != expected_value:
            fail(
                f"VSIX manifest Identity {attribute}={actual_value!r} does not match "
                f"package.json value {expected_value!r}"
            )
    if not identity.get("Language"):
        fail("VSIX manifest Identity must declare a Language")

    display = exactly_one(root, "DisplayName", "extension.vsixmanifest")
    if (display.text or "") != info["display_name"]:
        fail("VSIX manifest DisplayName does not match package.json displayName")
    description = exactly_one(root, "Description", "extension.vsixmanifest")
    if (description.text or "") != info["description"]:
        fail("VSIX manifest Description does not match package.json description")
    if info["categories"]:
        categories = exactly_one(root, "Categories", "extension.vsixmanifest")
        if (categories.text or "") != ", ".join(info["categories"]):
            fail("VSIX manifest Categories do not match package.json categories")
    if info["keywords"]:
        tags = exactly_one(root, "Tags", "extension.vsixmanifest")
        if (tags.text or "") != ";".join(info["keywords"]):
            fail("VSIX manifest Tags do not match package.json keywords")

    engine_properties = [
        element
        for element in elements_by_local(root, "Property")
        if element.get("Id") == ENGINE_PROPERTY
    ]
    if len(engine_properties) != 1:
        fail("VSIX manifest must contain exactly one VS Code Engine property")
    if engine_properties[0].get("Value") != info["engines_vscode"]:
        fail("VSIX manifest Engine property does not match package.json engines.vscode")

    targets = elements_by_local(root, "InstallationTarget")
    if len(targets) != 1:
        fail("VSIX manifest must contain exactly one InstallationTarget")
    if targets[0].get("Id") != INSTALLATION_TARGET_ID:
        fail("VSIX manifest InstallationTarget must address VS Code")
    expected_target_version = f"[{info['min_vscode_version']}, )"
    if targets[0].get("Version") != expected_target_version:
        fail(
            f"VSIX manifest InstallationTarget Version must be "
            f"{expected_target_version!r} for engines.vscode {info['engines_vscode']!r}"
        )

    internal = {arc[len("extension/"):] for arc in entries if arc.startswith("extension/")}
    expected = set(expected_assets(info, internal))
    actual_assets: list[tuple[str, str]] = []
    for asset in elements_by_local(root, "Asset"):
        asset_type = asset.get("Type")
        asset_path = asset.get("Path")
        if not asset_type or not asset_path:
            fail("every VSIX Asset must declare Type and Path")
        if asset.get("Addressable") != "true":
            fail(f"VSIX Asset {asset_path} must be Addressable")
        if asset_path not in entries:
            fail(f"VSIX Asset points at a file that is not packaged: {asset_path}")
        actual_assets.append((asset_type, asset_path))
    if len(actual_assets) != len(set(actual_assets)):
        fail("VSIX manifest contains duplicate Assets")
    if set(actual_assets) != expected:
        fail(
            "VSIX manifest Assets do not match the packaged extension files: "
            f"expected {sorted(expected)}, found {sorted(actual_assets)}"
        )


def verify_content_types(entries: dict[str, bytes]) -> None:
    root = parse_xml(entries["[Content_Types].xml"], "[Content_Types].xml")
    if local_name(root.tag) != "Types":
        fail("[Content_Types].xml root element must be Types")
    defaults: dict[str, str] = {}
    overrides: dict[str, str] = {}
    for element in root.iter():
        name = local_name(element.tag)
        if name == "Default":
            extension = element.get("Extension")
            content_type = element.get("ContentType")
            if not extension or not content_type:
                fail("every Content_Types Default must declare Extension and ContentType")
            if extension.lower() in defaults:
                fail(f"[Content_Types].xml duplicates Default for .{extension}")
            defaults[extension.lower()] = content_type
        elif name == "Override":
            part_name = element.get("PartName")
            content_type = element.get("ContentType")
            if not part_name or not content_type:
                fail("every Content_Types Override must declare PartName and ContentType")
            if part_name in overrides:
                fail(f"[Content_Types].xml duplicates Override for {part_name}")
            overrides[part_name] = content_type

    present_suffixes: set[str] = set()
    for arc in sorted(entries):
        if arc == "[Content_Types].xml":
            continue
        part_name = "/" + arc
        if part_name in overrides:
            if overrides[part_name] != "text/plain":
                fail(f"[Content_Types].xml Override for {arc} must be text/plain")
            continue
        file_name = arc.rsplit("/", 1)[-1]
        if "." not in file_name:
            fail(f"[Content_Types].xml does not cover extensionless entry {arc}")
        suffix = file_name.rsplit(".", 1)[-1].lower()
        present_suffixes.add(suffix)
        if suffix not in CONTENT_TYPES:
            fail(f"packaged entry has an unsupported extension: {arc}")
        if defaults.get(suffix) != CONTENT_TYPES[suffix]:
            fail(f"[Content_Types].xml Default for .{suffix} is missing or incorrect")
    if set(defaults) != present_suffixes:
        fail(
            "[Content_Types].xml Defaults do not match the packaged file "
            f"extensions: declared {sorted(defaults)}, present {sorted(present_suffixes)}"
        )
    expected_overrides = {
        "/" + arc
        for arc in entries
        if arc != "[Content_Types].xml" and "." not in arc.rsplit("/", 1)[-1]
    }
    if set(overrides) != expected_overrides:
        fail(
            "[Content_Types].xml Overrides do not match the packaged "
            f"extensionless entries: declared {sorted(overrides)}, "
            f"present {sorted(expected_overrides)}"
        )


def verify_contents_manifest(
    path: Path,
    entries: dict[str, bytes],
    actual_sha256: str,
    actual_size: int,
    info: dict,
    expected_source_sha: str | None,
    vsix_name: str,
) -> str | None:
    try:
        contents = json.loads(path.read_bytes().decode("utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as error:
        fail(f"contents manifest is not valid UTF-8 JSON: {error}")
    if not isinstance(contents, dict):
        fail("contents manifest top level must be a JSON object")
    if contents.get("format") != CONTENTS_FORMAT:
        fail(f"contents manifest format must be {CONTENTS_FORMAT!r}")
    if contents.get("status") != "provisional":
        fail("contents manifest status must be 'provisional' for this packager")

    recorded_sha = contents.get("source_sha")
    if recorded_sha is not None:
        if not isinstance(recorded_sha, str) or not SOURCE_SHA_RE.fullmatch(recorded_sha):
            fail(f"contents manifest source_sha is malformed: {recorded_sha!r}")
        recorded_sha = recorded_sha.lower()
    if expected_source_sha is not None and recorded_sha != expected_source_sha:
        fail(
            f"contents manifest source_sha {recorded_sha!r} does not match "
            f"expected source SHA {expected_source_sha!r}"
        )

    extension = contents.get("extension")
    expected_extension = {
        "name": info["name"],
        "publisher": info["publisher"],
        "version": info["version"],
        "display_name": info["display_name"],
        "engines": {"vscode": info["engines_vscode"]},
    }
    if extension != expected_extension:
        fail("contents manifest extension block does not match package.json")

    recorded_vsix = contents.get("vsix")
    if not isinstance(recorded_vsix, dict):
        fail("contents manifest must contain a vsix block")
    if recorded_vsix.get("file") != vsix_name:
        fail("contents manifest vsix.file does not match the artifact file name")
    if recorded_vsix.get("sha256") != actual_sha256:
        fail("contents manifest vsix.sha256 does not match the artifact SHA-256")
    if recorded_vsix.get("size") != actual_size:
        fail("contents manifest vsix.size does not match the artifact size")

    files = contents.get("files")
    if not isinstance(files, list):
        fail("contents manifest must contain a files list")
    recorded_files: dict[str, dict] = {}
    for entry in files:
        if not isinstance(entry, dict) or not isinstance(entry.get("path"), str):
            fail("every contents manifest file entry must declare a path")
        if entry["path"] in recorded_files:
            fail(f"contents manifest lists {entry['path']} more than once")
        recorded_files[entry["path"]] = entry
    if set(recorded_files) != set(entries):
        fail("contents manifest file list does not match the VSIX entries")
    for arc, data in sorted(entries.items()):
        recorded = recorded_files[arc]
        if recorded.get("sha256") != digest_bytes(data) or recorded.get("size") != len(data):
            fail(f"contents manifest entry for {arc} does not match the packaged bytes")
    return recorded_sha


def verify_checksum_file(path: Path, actual_sha256: str, vsix_name: str) -> None:
    try:
        text = path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as error:
        fail(f"checksum file is not readable UTF-8: {error}")
    lines = [line for line in text.splitlines() if line != ""]
    if len(lines) != 1:
        fail("provisional checksum manifest must contain exactly one line")
    match = CHECKSUM_LINE_RE.fullmatch(lines[0])
    if match is None:
        fail("checksum manifest line must be '<sha256>  <file>' with two spaces")
    recorded_sha, recorded_name = match.groups()
    if recorded_name != vsix_name:
        fail(f"checksum manifest names {recorded_name!r}, expected {vsix_name!r}")
    if recorded_sha != actual_sha256:
        fail("checksum manifest SHA-256 does not match the artifact")


def verify_command(args: argparse.Namespace) -> int:
    expected_source_sha = normalize_source_sha(
        args.source_sha, required=False, allow_unrecorded=True
    )
    vsix_path = args.vsix.resolve()
    if not vsix_path.is_file():
        fail(f"missing VSIX artifact: {vsix_path}")
    data = vsix_path.read_bytes()
    actual_sha256 = digest_bytes(data)
    try:
        archive = zipfile.ZipFile(io.BytesIO(data))
    except zipfile.BadZipFile as error:
        fail(f"artifact is not a readable zip/VSIX file: {error}")

    with archive:
        bad_entry = archive.testzip()
        if bad_entry is not None:
            fail(f"zip entry failed its CRC check (tampered artifact?): {bad_entry}")
        infos = archive.infolist()
        names = [info.filename for info in infos]
        if not names:
            fail("VSIX artifact is empty")
        if len(names) != len(set(names)):
            fail("VSIX artifact contains duplicate entries")
        total_size = 0
        for zip_info in infos:
            entry_name = zip_info.filename
            parts = entry_name.split("/")
            if entry_name.endswith("/"):
                fail(f"VSIX must contain files only, found directory entry: {entry_name}")
            if (
                entry_name.startswith("/")
                or "\\" in entry_name
                or "//" in entry_name
                or any(part == ".." for part in parts)
                or re.match(r"^[A-Za-z]:", entry_name)
            ):
                fail(f"unsafe VSIX entry path: {entry_name!r}")
            try:
                entry_name.encode("ascii")
            except UnicodeEncodeError:
                fail(f"VSIX entry path must be ASCII: {entry_name!r}")
            if entry_name not in ROOT_ENTRIES and not entry_name.startswith("extension/"):
                fail(f"unexpected VSIX entry outside extension/: {entry_name}")
            if entry_name.startswith("extension/"):
                check_not_excluded(entry_name[len("extension/"):])
            if zip_info.compress_type != zipfile.ZIP_STORED:
                fail(f"VSIX entry is not stored uncompressed as this packager writes: {entry_name}")
            if zip_info.date_time != FIXED_ZIP_DATE or zip_info.create_system != 0:
                fail(f"VSIX entry does not carry reproducible zip metadata: {entry_name}")
            if zip_info.file_size > MAX_FILE_BYTES:
                fail(f"VSIX entry is unexpectedly large: {entry_name}")
            total_size += zip_info.file_size
        if total_size > MAX_TOTAL_BYTES:
            fail("VSIX uncompressed content exceeds the provisional size limit")
        for required_entry in sorted(ROOT_ENTRIES | {"extension/package.json"}):
            if required_entry not in names:
                fail(f"VSIX is missing required entry: {required_entry}")
        try:
            entries = {name: archive.read(name) for name in names}
        except (zipfile.BadZipFile, RuntimeError) as error:
            fail(f"VSIX entry could not be read (tampered artifact?): {error}")

    try:
        pkg = json.loads(entries["extension/package.json"].decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        fail(f"packaged package.json is not valid UTF-8 JSON: {error}")
    available_internal = {
        arc[len("extension/"):] for arc in entries if arc.startswith("extension/")
    }
    info = validate_package(pkg, available_internal)
    if args.expected_version is not None and args.expected_version != info["version"]:
        fail(
            f"expected version {args.expected_version!r} does not match "
            f"packaged version {info['version']!r}"
        )
    if args.expected_publisher is not None and args.expected_publisher != info["publisher"]:
        fail(
            f"expected publisher {args.expected_publisher!r} does not match "
            f"packaged publisher {info['publisher']!r}"
        )

    verify_manifest(entries, info)
    verify_content_types(entries)
    check_js_requires(entries)

    recorded_source_sha: str | None = None
    if args.contents is not None:
        recorded_source_sha = verify_contents_manifest(
            args.contents.resolve(),
            entries,
            actual_sha256,
            len(data),
            info,
            expected_source_sha,
            vsix_path.name,
        )
    if args.checksum is not None:
        verify_checksum_file(args.checksum.resolve(), actual_sha256, vsix_path.name)

    source_sha = expected_source_sha or recorded_source_sha
    print(f"verified={vsix_path}")
    print(f"sha256={actual_sha256}")
    print(f"extension={info['publisher']}.{info['name']}@{info['version']}")
    print(f"source_sha={source_sha if source_sha is not None else 'unrecorded'}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    build_parser = subparsers.add_parser(
        "build", help="build a provisional VSIX, checksum and contents manifest"
    )
    build_parser.add_argument("--repo", required=True, type=Path, help="checkout root")
    build_parser.add_argument(
        "--output-dir", required=True, type=Path, help="directory for the VSIX outputs"
    )
    build_parser.add_argument(
        "--source-sha",
        help="exact 40-character commit SHA the package is built from",
    )
    build_parser.add_argument(
        "--allow-unrecorded-source",
        action="store_true",
        help="local preview only: build without recording a source SHA",
    )
    build_parser.add_argument(
        "--expected-version",
        help="fail unless package.json declares exactly this version",
    )
    build_parser.set_defaults(func=build_command)

    verify_parser = subparsers.add_parser(
        "verify", help="fail-closed verification of a produced VSIX artifact"
    )
    verify_parser.add_argument("--vsix", required=True, type=Path, help="VSIX file to verify")
    verify_parser.add_argument("--contents", type=Path, help="contents manifest JSON")
    verify_parser.add_argument(
        "--checksum", type=Path, help="SHA256SUMS.txt for the artifact"
    )
    verify_parser.add_argument("--source-sha", help="exact expected source commit SHA")
    verify_parser.add_argument("--expected-version", help="exact expected extension version")
    verify_parser.add_argument(
        "--expected-publisher", help="exact expected extension publisher"
    )
    verify_parser.set_defaults(func=verify_command)

    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
