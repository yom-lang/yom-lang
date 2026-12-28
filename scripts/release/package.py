#!/usr/bin/env python3
"""Build a deterministic Yom release archive for one native host.

The archive layout is::

    yom-v<version>-<platform>/
        bin/yom[.exe]
        README.md
        GETTING_STARTED.md
        RELEASE_NOTES.md
        VERSION
        docs/...
        examples/...
        runtime/yom_runtime.c
        runtime/README.md
        stdlib/std/*.yom

Archive metadata is normalized so packaging the same commit with the same
inputs is byte-reproducible on either host.  The script is standard-library
only and never inspects or modifies the checkout.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import re
import shutil
import sys
import tarfile
import tempfile
import tomllib
import zipfile
from pathlib import Path
from typing import NoReturn

VERSION_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$")
PLATFORMS = {
    "linux-x86_64": (".tar.gz", "yom"),
    "windows-x86_64": (".zip", "yom.exe"),
}
RUNTIME_README = """# Yom runtime source

`yom_runtime.c` is the C runtime shim whose compiled static archive is
embedded in the `yom` executable. It is included for transparency and
audit; no separate runtime file is required to compile or run Yom
programs. See `../docs/RUNTIME.md` for the ABI and runtime behavior.
"""


def fail(message: str) -> NoReturn:
    raise SystemExit(f"package.py: {message}")


def read_text(path: Path) -> str:
    return path.read_text(encoding="utf-8")


def copy_file(source: Path, destination: Path, mode: int | None = None) -> None:
    if not source.is_file():
        fail(f"missing required source file: {source}")
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, destination)
    if mode is not None:
        destination.chmod(mode)


def copy_selected_docs(repo: Path, target: Path) -> None:
    docs = repo / "docs"
    if not docs.is_dir():
        fail(f"missing docs directory: {docs}")
    excluded_top = {"OPENCODE_WORKFLOW.md", "AGENTS.md"}
    excluded_dirs = {"phase-0", "phase-1", "phase-2"}
    for source in sorted(docs.rglob("*")):
        relative = source.relative_to(docs)
        if relative.parts[0] in excluded_dirs:
            continue
        if relative.as_posix() in excluded_top:
            continue
        if not source.is_file():
            continue
        copy_file(source, target / relative)


def build_staging(repo: Path, staging_root: Path, binary: Path, version: str, platform: str) -> None:
    _, binary_name = PLATFORMS[platform]
    if not binary.is_file():
        fail(f"missing release binary: {binary}")
    if binary.name.lower() != binary_name.lower():
        fail(f"platform {platform} expects a {binary_name} binary, got {binary.name}")

    archive_stem = f"yom-v{version}-{platform}"
    root = staging_root / archive_stem
    bin_dir = root / "bin"
    copy_file(binary, bin_dir / binary_name, 0o755)

    for name in ("README.md",):
        copy_file(repo / name, root / name)
    copy_file(repo / "docs" / "AI_AGENTS.md", root / "AGENTS.md")
    copy_file(repo / "docs" / "GETTING_STARTED.md", root / "GETTING_STARTED.md")
    release_notes = repo / "docs" / "releases" / f"v{version}.md"
    copy_file(release_notes, root / "RELEASE_NOTES.md")
    (root / "VERSION").write_text(f"{version}\n", encoding="utf-8", newline="\n")

    copy_selected_docs(repo, root / "docs")

    examples = repo / "examples"
    if not examples.is_dir():
        fail(f"missing examples directory: {examples}")
    for source in sorted(examples.rglob("*")):
        if source.is_file():
            copy_file(source, root / "examples" / source.relative_to(examples))

    stdlib = repo / "stdlib" / "std"
    if not stdlib.is_dir():
        fail(f"missing stdlib directory: {stdlib}")
    for source in sorted(stdlib.glob("*.yom")):
        copy_file(source, root / "stdlib" / "std" / source.name)

    copy_file(repo / "crates" / "yom-runtime" / "src" / "runtime.c", root / "runtime" / "yom_runtime.c")
    (root / "runtime" / "README.md").write_text(RUNTIME_README, encoding="utf-8", newline="\n")

    if not any(bin_dir.iterdir()):
        fail("staged archive has no binary")


def archive_files(root: Path) -> list[tuple[str, Path]]:
    files: list[tuple[str, Path]] = []
    for path in sorted(root.rglob("*")):
        if path.is_file():
            files.append((path.relative_to(root).as_posix(), path))
    return files


def write_tar_gz(root: Path, output: Path) -> None:
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("wb") as raw:
        with gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as gz:
            with tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as archive:
                for relative, source in archive_files(root):
                    info = tarfile.TarInfo(f"{root.name}/{relative}")
                    info.size = source.stat().st_size
                    info.mode = 0o755 if relative.startswith("bin/") else 0o644
                    info.uid = 0
                    info.gid = 0
                    info.uname = ""
                    info.gname = ""
                    info.mtime = 0
                    with source.open("rb") as handle:
                        archive.addfile(info, handle)


def write_zip(root: Path, output: Path) -> None:
    output.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(output, mode="w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for relative, source in archive_files(root):
            info = zipfile.ZipInfo(f"{root.name}/{relative}", date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 0
            info.external_attr = 0
            archive.writestr(info, source.read_bytes(), compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)


def verify_utf8_files(root: Path) -> None:
    for relative, source in archive_files(root):
        if source.suffix.lower() in {".md", ".yom", ".c", ".txt"} or source.name == "VERSION":
            try:
                source.read_bytes().decode("utf-8")
            except UnicodeDecodeError as error:
                fail(f"non-UTF-8 text file staged at {relative}: {error}")


def package(repo: Path, binary: Path, platform: str, version: str, output_dir: Path) -> Path:
    if not VERSION_RE.fullmatch(version):
        fail(f"invalid release version: {version!r}")
    if platform not in PLATFORMS:
        fail(f"unknown platform {platform!r}; expected one of {', '.join(sorted(PLATFORMS))}")
    archive_ext, _ = PLATFORMS[platform]
    archive_name = f"yom-v{version}-{platform}{archive_ext}"

    workspace = tomllib.loads(read_text(repo / "Cargo.toml"))
    package_version = workspace["workspace"]["package"]["version"]
    if version.split("-", 1)[0] != package_version:
        fail(
            f"release version {version} does not match workspace package version {package_version}"
        )

    with tempfile.TemporaryDirectory(prefix="yom-package-") as temporary:
        staging = Path(temporary)
        build_staging(repo, staging, binary, version, platform)
        root = staging / f"yom-v{version}-{platform}"
        verify_utf8_files(root)
        output = output_dir / archive_name
        output_dir.mkdir(parents=True, exist_ok=True)
        if output.exists():
            output.unlink()
        if archive_ext == ".tar.gz":
            write_tar_gz(root, output)
        else:
            write_zip(root, output)

    digest = hashlib.sha256(output.read_bytes()).hexdigest()
    print(f"archive={output}")
    print(f"size={output.stat().st_size}")
    print(f"sha256={digest}")
    return output


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", required=True, type=Path, help="checkout root")
    parser.add_argument("--binary", required=True, type=Path, help="built release yom binary")
    parser.add_argument("--platform", required=True, choices=sorted(PLATFORMS))
    parser.add_argument("--version", required=True, help="release version, for example 0.1.0-alpha.1")
    parser.add_argument("--output", required=True, type=Path, help="output directory for the archive")
    args = parser.parse_args(argv)
    package(args.repo.resolve(), args.binary.resolve(), args.platform, args.version, args.output.resolve())
    return 0


if __name__ == "__main__":
    sys.exit(main())
