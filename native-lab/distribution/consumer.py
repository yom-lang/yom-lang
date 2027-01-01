#!/usr/bin/env python3
"""NI-04 offline native package consumer.

Usage: python consumer.py --consumer-dir DIR --output PATH

Validates manifest.json, lock.json, and the referenced package.json in
the exact order fixed by planning/native/NI-04.md, verifies SHA-256
digests over staged artifact/header bytes, and only then invokes the
host C compiler/linker with a fixed argv list (no shell, no network,
no package scripts). On success it prints the schema-1 resolution
record to stdout; diagnostics are ``error: <field>: <reason>`` on
stderr with exit 1.
"""

import hashlib
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

LINUX_TARGET = "x86_64-unknown-linux-gnu"
WINDOWS_TARGET = "x86_64-pc-windows-msvc"
CANONICAL_SYMBOL = "yom_bytecount_v1_count"
SYMBOL_RE = re.compile(r"yom_[a-z][a-z0-9_]*_v1_count")
VERSION_RE = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+")
SHA256_RE = re.compile(r"[0-9a-f]{64}")
DRIVE_RE = re.compile(r"^[A-Za-z]:")


class ConsumerError(Exception):
    def __init__(self, field, message):
        super().__init__(message)
        self.field = field
        self.message = message


class DuplicateKey(Exception):
    def __init__(self, key):
        super().__init__(key)
        self.key = key


def fail(field, message):
    raise ConsumerError(field, message)


def strict_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise DuplicateKey(key)
        result[key] = value
    return result


def reject_constant(value):
    raise ValueError("invalid JSON constant " + value)


def load_json(path, document):
    try:
        text = path.read_bytes().decode("utf-8")
    except OSError as exc:
        fail(document, "cannot read file (%s)" % (exc.strerror or exc))
    except UnicodeDecodeError:
        fail(document, "expected UTF-8 JSON")
    try:
        return json.loads(
            text, object_pairs_hook=strict_object, parse_constant=reject_constant
        )
    except DuplicateKey as exc:
        fail("%s.%s" % (document, exc.key), "duplicate key")
    except json.JSONDecodeError as exc:
        fail(document, "invalid JSON (%s)" % exc.msg)
    except (ValueError, RecursionError):
        fail(document, "invalid JSON value or nesting")


def exact_keys(value, required, prefix, object_field):
    if type(value) is not dict:
        fail(object_field, "expected object")
    for key in required:
        if key not in value:
            fail(prefix + key, "missing required field")
    for key in sorted(value):
        if key not in required:
            fail(prefix + key, "unexpected field")


def expect_int(value, field, expected):
    if type(value) is not int or value != expected:
        fail(field, "expected integer %d" % expected)


def expect_int_at_least(value, field, minimum):
    if type(value) is not int or value < minimum:
        fail(field, "expected integer >= %d" % minimum)


def expect_string(value, field, expected):
    if type(value) is not str or value != expected:
        fail(field, 'expected "%s"' % expected)


def expect_string_type(value, field):
    if type(value) is not str:
        fail(field, "expected string")


def expect_nonempty_string(value, field):
    if type(value) is not str or value == "":
        fail(field, "expected nonempty string")


def expect_allowed(value, field, allowed):
    if type(value) is not str or value not in allowed:
        fail(field, "expected one of %s" % ", ".join(sorted(allowed)))


def expect_pattern(value, field, pattern, reason):
    if type(value) is not str or not re.fullmatch(pattern, value):
        fail(field, reason)


def check_path_syntax(value, field, allow_dotdot):
    if type(value) is not str:
        fail(field, "expected string")
    if (value == "" or "\\" in value or value.startswith("/")
            or DRIVE_RE.match(value)):
        fail(field, "expected relative path with / separators")
    parts = value.split("/")
    if any(part == "" for part in parts):
        fail(field, "expected relative path with / separators")
    if not allow_dotdot and any(part in (".", "..") for part in parts):
        fail(field, "path must not contain . or .. components")


def resolve_contained_file(base_dir, relative, field):
    check_path_syntax(relative, field, allow_dotdot=False)
    candidate = base_dir.joinpath(*relative.split("/"))
    try:
        resolved = candidate.resolve(strict=True)
    except (OSError, RuntimeError):
        fail(field, "path does not exist or cannot be resolved")
    if not resolved.is_file():
        fail(field, "path is not a regular file")
    if not resolved.is_relative_to(base_dir):
        fail(field, "path escapes its owning directory")
    return resolved


def resolve_dependency_dir(consumer_dir, relative):
    field = "manifest.dependencies.bytecount.path"
    check_path_syntax(relative, field, allow_dotdot=True)
    candidate = consumer_dir.joinpath(*relative.split("/"))
    try:
        resolved = candidate.resolve(strict=True)
    except (OSError, RuntimeError):
        fail(field, "dependency directory does not exist")
    if not resolved.is_dir():
        fail(field, "dependency path is not a directory")
    return resolved


def validate_manifest(consumer_dir):
    data = load_json(consumer_dir / "manifest.json", "manifest")
    exact_keys(data, ("schema", "package", "entry", "dependencies"),
               "manifest.", "manifest")
    expect_int(data["schema"], "manifest.schema", 1)
    expect_string(data["package"], "manifest.package", "bytecount-consumer")
    if type(data["entry"]) is not str:
        fail("manifest.entry", "expected string")
    entry_resolved = resolve_contained_file(
        consumer_dir, data["entry"], "manifest.entry")
    dependencies = data["dependencies"]
    if type(dependencies) is not dict:
        fail("manifest.dependencies", "expected object")
    if set(dependencies) != {"bytecount"}:
        fail("manifest.dependencies", "expected exactly the bytecount dependency")
    dependency = dependencies["bytecount"]
    exact_keys(dependency, ("path", "abi_major"),
               "manifest.dependencies.bytecount.",
               "manifest.dependencies.bytecount")
    if type(dependency["path"]) is not str:
        fail("manifest.dependencies.bytecount.path", "expected string")
    check_path_syntax(dependency["path"],
                      "manifest.dependencies.bytecount.path",
                      allow_dotdot=True)
    expect_int(dependency["abi_major"],
               "manifest.dependencies.bytecount.abi_major", 1)
    return entry_resolved, dependency


def validate_lock(consumer_dir):
    data = load_json(consumer_dir / "lock.json", "lock")
    exact_keys(data, ("schema", "dependencies"), "lock.", "lock")
    expect_int(data["schema"], "lock.schema", 1)
    dependencies = data["dependencies"]
    if type(dependencies) is not dict:
        fail("lock.dependencies", "expected object")
    if set(dependencies) != {"bytecount"}:
        fail("lock.dependencies", "dependency keys do not equal manifest keys")
    prefix = "lock.dependencies.bytecount."
    dependency = dependencies["bytecount"]
    exact_keys(dependency,
               ("version", "provider", "abi_major", "target", "symbol",
                "artifact", "header"),
               prefix, prefix[:-1])
    expect_pattern(dependency["version"], prefix + "version", VERSION_RE,
                   "expected version matching ^[0-9]+\\.[0-9]+\\.[0-9]+$")
    expect_allowed(dependency["provider"], prefix + "provider", ("c", "rust"))
    expect_int_at_least(dependency["abi_major"], prefix + "abi_major", 1)
    expect_allowed(dependency["target"], prefix + "target",
                   (LINUX_TARGET, WINDOWS_TARGET))
    expect_pattern(dependency["symbol"], prefix + "symbol", SYMBOL_RE,
                   "expected string matching yom_[a-z][a-z0-9_]*_v1_count")
    artifact = dependency["artifact"]
    exact_keys(artifact, ("path", "kind", "sha256"),
               prefix + "artifact.", prefix + "artifact")
    expect_nonempty_string(artifact["path"], prefix + "artifact.path")
    expect_allowed(artifact["kind"], prefix + "artifact.kind",
                   ("object", "staticlib"))
    expect_string_type(artifact["sha256"], prefix + "artifact.sha256")
    header = dependency["header"]
    exact_keys(header, ("path", "sha256"), prefix + "header.",
               prefix + "header")
    expect_nonempty_string(header["path"], prefix + "header.path")
    expect_string_type(header["sha256"], prefix + "header.sha256")
    return dependency


def validate_package(package_dir):
    data = load_json(package_dir / "package.json", "package")
    exact_keys(data,
               ("schema", "name", "version", "provider", "abi_major",
                "target", "symbol", "artifact", "header"),
               "package.", "package")
    expect_int(data["schema"], "package.schema", 1)
    expect_nonempty_string(data["name"], "package.name")
    expect_pattern(data["version"], "package.version", VERSION_RE,
                   "expected version matching ^[0-9]+\\.[0-9]+\\.[0-9]+$")
    expect_allowed(data["provider"], "package.provider", ("c", "rust"))
    expect_int_at_least(data["abi_major"], "package.abi_major", 1)
    expect_allowed(data["target"], "package.target",
                   (LINUX_TARGET, WINDOWS_TARGET))
    expect_pattern(data["symbol"], "package.symbol", SYMBOL_RE,
                   "expected string matching yom_[a-z][a-z0-9_]*_v1_count")
    artifact = data["artifact"]
    exact_keys(artifact, ("path", "kind"), "package.artifact.",
               "package.artifact")
    expect_nonempty_string(artifact["path"], "package.artifact.path")
    expect_allowed(artifact["kind"], "package.artifact.kind",
                   ("object", "staticlib"))
    header = data["header"]
    exact_keys(header, ("path",), "package.header.", "package.header")
    expect_nonempty_string(header["path"], "package.header.path")
    return data


def expected_artifact(win, provider):
    if provider == "c":
        if win:
            return "lib/bytecount_c.obj", "object", "provider.obj"
        return "lib/bytecount_c.o", "object", "provider.o"
    if win:
        return "lib/bytecount_rust.lib", "staticlib", "provider.lib"
    return "lib/libbytecount_rust.a", "staticlib", "provider.a"


def cross_check(manifest_dependency, lock_dependency, package, win, host_target):
    if package["name"] != "bytecount":
        fail("bytecount.name", "package name does not equal dependency key")
    if not (manifest_dependency["abi_major"] == lock_dependency["abi_major"]
            == package["abi_major"]):
        fail("bytecount.abi_major", "abi_major values do not all equal the request")
    if package["version"] != lock_dependency["version"]:
        fail("bytecount.version", "package and lock versions differ")
    if package["provider"] != lock_dependency["provider"]:
        fail("bytecount.provider", "package and lock providers differ")
    if package["target"] != lock_dependency["target"] or package["target"] != host_target:
        fail("bytecount.target", "package/lock target is not this host")
    if package["symbol"] != lock_dependency["symbol"]:
        fail("bytecount.symbol", "package and lock symbols differ")
    if package["symbol"] != CANONICAL_SYMBOL:
        fail("bytecount.symbol", "symbol is not the canonical v1 symbol")
    expected_path, expected_kind, _staged = expected_artifact(
        win, package["provider"])
    if (package["artifact"]["path"] != lock_dependency["artifact"]["path"]
            or package["artifact"]["path"] != expected_path):
        fail("bytecount.artifact.path",
             "artifact path is not the exact host/provider path")
    if (package["artifact"]["kind"] != lock_dependency["artifact"]["kind"]
            or package["artifact"]["kind"] != expected_kind):
        fail("bytecount.artifact.kind",
             "artifact kind is not the exact provider kind")
    if (package["header"]["path"] != lock_dependency["header"]["path"]
            or package["header"]["path"] != "include/binding.h"):
        fail("bytecount.header.path", "header path is not include/binding.h")


def verify_staged_bytes(package_dir, relative, sha256, path_field, sha_field):
    resolved = resolve_contained_file(package_dir, relative, path_field)
    if not SHA256_RE.fullmatch(sha256):
        fail(sha_field, "expected exactly 64 lowercase hex digits")
    try:
        contents = resolved.read_bytes()
    except OSError as exc:
        fail(path_field, "cannot read file (%s)" % (exc.strerror or exc))
    if hashlib.sha256(contents).hexdigest() != sha256:
        fail(sha_field, "digest mismatch")
    return contents


def build_and_record(win, entry_resolved, package, lock_dependency,
                     artifact_bytes, header_bytes, output_arg):
    _path, _kind, staged_artifact = expected_artifact(win, package["provider"])
    try:
        entry_bytes = entry_resolved.read_bytes()
    except OSError as exc:
        fail("manifest.entry", "cannot read file (%s)" % (exc.strerror or exc))

    compiler = shutil.which("cl" if win else "cc")
    if not compiler:
        fail("compiler", "C compiler not found on PATH")

    with tempfile.TemporaryDirectory(prefix="ni04-consumer-") as build_name:
        build = Path(build_name)
        try:
            (build / "consumer.c").write_bytes(entry_bytes)
            (build / "binding.h").write_bytes(header_bytes)
            (build / staged_artifact).write_bytes(artifact_bytes)
        except OSError as exc:
            fail("compiler", "cannot stage build inputs (%s)"
                 % (exc.strerror or exc))
        staged_exe = build / ("consumer.exe" if win else "consumer")
        if win:
            argv = [compiler, "/nologo", "/std:c11", "/W4", "/I" + str(build),
                    str(build / "consumer.c"), str(build / staged_artifact),
                    "/Fe:" + str(staged_exe)]
        else:
            argv = [compiler, "-std=c11", "-Wall", "-Wextra", "-I" + str(build),
                    str(build / "consumer.c"), str(build / staged_artifact),
                    "-o", str(staged_exe)]
        proc = subprocess.run(argv, shell=False, cwd=str(build),
                              capture_output=True, text=True,
                              encoding="utf-8", errors="replace", timeout=180)
        if proc.returncode != 0:
            if proc.stdout:
                print(proc.stdout, file=sys.stderr, end="")
            if proc.stderr:
                print(proc.stderr, file=sys.stderr, end="")
            fail("compiler", "compiler failed rc=%d" % proc.returncode)
        if not staged_exe.is_file():
            fail("compiler", "compiler produced no executable")

        output_path = Path(output_arg).absolute()
        try:
            output_path.parent.mkdir(parents=True, exist_ok=True)
            shutil.move(str(staged_exe), str(output_path))
        except OSError as exc:
            fail("output", "cannot write output (%s)" % (exc.strerror or exc))

    record = {
        "schema": 1,
        "dependency": "bytecount",
        "name": package["name"],
        "version": package["version"],
        "provider": package["provider"],
        "abi_major": package["abi_major"],
        "target": package["target"],
        "symbol": package["symbol"],
        "artifact": {
            "path": package["artifact"]["path"],
            "kind": package["artifact"]["kind"],
            "sha256": lock_dependency["artifact"]["sha256"],
        },
        "header": {
            "path": package["header"]["path"],
            "sha256": lock_dependency["header"]["sha256"],
        },
        "output": str(output_path),
    }
    print(json.dumps(record, indent=2))
    return 0


def parse_cli(argv):
    consumer_dir = None
    output = None
    positional = []
    index = 1
    while index < len(argv):
        arg = argv[index]
        if arg in ("--consumer-dir", "--output"):
            if index + 1 >= len(argv):
                return None
            value = argv[index + 1]
            if arg == "--consumer-dir":
                if consumer_dir is not None:
                    return None
                consumer_dir = value
            else:
                if output is not None:
                    return None
                output = value
            index += 2
        elif arg.startswith("--consumer-dir="):
            if consumer_dir is not None:
                return None
            consumer_dir = arg.split("=", 1)[1]
            index += 1
        elif arg.startswith("--output="):
            if output is not None:
                return None
            output = arg.split("=", 1)[1]
            index += 1
        elif arg.startswith("-"):
            return None
        else:
            positional.append(arg)
            index += 1
    if positional:
        if consumer_dir is None:
            consumer_dir = positional.pop(0)
        if output is None and positional:
            output = positional.pop(0)
    if positional or consumer_dir is None or output is None:
        return None
    return consumer_dir, output


def main(argv):
    parsed = parse_cli(argv)
    if parsed is None:
        print("usage: python consumer.py --consumer-dir DIR --output PATH",
              file=sys.stderr)
        return 2
    consumer_arg, output_arg = parsed
    try:
        win = sys.platform.startswith("win")
        if win:
            host_target = WINDOWS_TARGET
        elif sys.platform.startswith("linux"):
            host_target = LINUX_TARGET
        else:
            host_target = ""
        consumer_dir = Path(consumer_arg).resolve()
        entry_resolved, manifest_dependency = validate_manifest(consumer_dir)
        lock_dependency = validate_lock(consumer_dir)
        package_dir = resolve_dependency_dir(
            consumer_dir, manifest_dependency["path"])
        package = validate_package(package_dir)
        cross_check(manifest_dependency, lock_dependency, package,
                    win, host_target)
        artifact_bytes = verify_staged_bytes(
            package_dir, package["artifact"]["path"],
            lock_dependency["artifact"]["sha256"],
            "bytecount.artifact.path", "bytecount.artifact.sha256")
        header_bytes = verify_staged_bytes(
            package_dir, package["header"]["path"],
            lock_dependency["header"]["sha256"],
            "bytecount.header.path", "bytecount.header.sha256")
        return build_and_record(win, entry_resolved, package, lock_dependency,
                                artifact_bytes, header_bytes, output_arg)
    except ConsumerError as exc:
        print("error: %s: %s" % (exc.field, exc.message), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
