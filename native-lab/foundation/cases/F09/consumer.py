"""Prepare one provider archive at a time; consume only after staging is gone."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

HERE = Path(__file__).resolve().parent
F08 = HERE.parent / "F08"
sys.path.insert(0, str(F08))
import consumer as offline

PROVIDERS = offline.SDK / "fixtures/v4"


def verify_archive(archive, description):
    package = archive.parent
    if {p.name for p in package.iterdir()} != {archive.name, "native.json", "yom.toml"}:
        raise RuntimeError(f"unexpected package inventory: {package}")
    document = json.loads(description.read_bytes())
    canonical = json.dumps(document, sort_keys=True, separators=(",", ":")) + "\n"
    digest = hashlib.sha256(canonical.encode("ascii")).hexdigest()
    marker = b"YNI4-PLAN:"
    data = archive.read_bytes()
    if data.count(marker) != 1 or marker + digest.encode() + b"\0" not in data:
        raise RuntimeError(f"incorrect plan marker: {archive}")
    descriptor = json.loads((package / "native.json").read_bytes())
    artifact = {"path": archive.name, "sha256": hashlib.sha256(data).hexdigest()}
    if (descriptor["artifact"] != artifact or descriptor["target"] != offline.TARGET or
            descriptor["package"] != package.name or any(
                descriptor[k] != document[k] for k in ("schema", "abi_major", "package", "exports"))):
        raise RuntimeError(f"incorrect descriptor: {archive}")


def source_package(root, name, source, dependencies):
    directory = root / name
    directory.mkdir()
    (directory / "main.yom").write_text(source, encoding="utf-8")
    manifest = f'''schema_version = 1
[package]
name = "{name}"
version = "0.1.0"
entry = "main.yom"
[dependencies]
'''
    for dependency in dependencies:
        manifest += f'{dependency} = {{ path = "../{dependency}" }}\n'
    (directory / "yom.toml").write_text(manifest)


def image_controls(root):
    # Use the actual public declaration in png, not a second predicate.
    cases = [(2, 1, 8), (3, 1, 8), (0, 1, 8), (2, 0, 8), (4294967295, 4294967295, 8), (2, 1, 7)]
    controls = []
    for index, (width, height, size) in enumerate(cases):
        name = f"control{index}"
        source_package(root, name, f'''import png

fn main():
    var pixels = buffer_new()
    while buffer_len(pixels) < {size}:
        buffer_push(pixels, 0)
    let image = png.Image {{ width: {width}, height: {height}, pixels: pixels }}
    assert buffer_len(image.pixels) == {size}
''', ["png"])
        controls.append((f"consumer/{name}", index == 0))
    return controls


def image_output():
    golden = json.loads((F08 / "expected.json").read_bytes())["image"]
    frame = bytes.fromhex(golden["frame_hex"])
    if frame[48:] != bytes.fromhex("ff0000ff00ff00ff"):
        raise RuntimeError("unexpected F08 pixels")
    return "".join(f"{int.from_bytes(frame[i:i+n], 'little')}\n" for i, n in [(24, 4), (32, 4), (40, 8)])


def prepare(base, language, case):
    root = base / "consumer"
    root.mkdir()
    fixture = HERE / case
    providers = fixture if case == "web" else PROVIDERS / case
    description = F08 / "image.json" if case == "image" else providers / "description.json"
    name = json.loads(description.read_bytes())["package"]
    archive = offline.prepare_archive(root, language, name, description, providers)
    verify_archive(archive, description)

    dependencies = [name] if case != "web" else []
    wrapper = {"image": "png", "web": "http"}.get(case)
    if wrapper:
        source_package(root, wrapper, (fixture / f"{wrapper}.yom").read_text(), [name])
        dependencies.append(wrapper)
    source_package(root, "app", (fixture / "main.yom").read_text(), dependencies)
    expected, tests = {"image": (image_output(), 3), "nested": ("AB\n", 2), "web": ("404\n", 1)}[case]
    controls = image_controls(root) if case == "image" else []
    (base / "consumption.json").write_text(json.dumps(dict(expected=expected, tests=tests, controls=controls)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--prepare-only", action="store_true")
    mode.add_argument("cli", nargs="?", type=Path)
    args = parser.parse_args()
    cli = None if args.prepare_only else args.cli.resolve(strict=True)
    for language in ("c", "rust"):
        for case in ("image", "nested", "web"):
            with TemporaryDirectory() as temp:
                base = Path(temp).resolve()
                prepare(base, language, case)
                print(f"{language} {case}: verified archive", flush=True)
                if cli is None:
                    continue
                offline.recorders(base / "tools")
                shutil.copy(cli, base / ("yom" + offline.EXE))
                if offline.WIN:
                    offline.windows_consume(base)
                else:
                    subprocess.run([sys.executable, "-B", F08 / "consumer.py", "--consume"],
                                   cwd=base, check=True)
                print(f"{language} {case}: offline archive-only consumption passed", flush=True)


if __name__ == "__main__":
    main()
