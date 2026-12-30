"""GH1's narrow file subset. The compiler remains the final package validator."""

from hashlib import sha256
import json
import platform
import re
import sys
import sysconfig
import tomllib

META = 1 << 20
SOURCE = 4 << 20
ARCHIVE = 64 << 20
NUMBER = r"(?:0|[1-9][0-9]*)"
VERSION = rf"{NUMBER}\.{NUMBER}\.{NUMBER}"
NAME = r"[a-z][a-z0-9_]*"
LIB = r"[A-Za-z][A-Za-z0-9_]*"
PROFILE = "borrowed_bytes_to_int_v1"
LINUX = "x86_64-unknown-linux-gnu"
WINDOWS = "x86_64-pc-windows-msvc"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def matches(pattern, value):
    return isinstance(value, str) and re.fullmatch(pattern, value) is not None


def host():
    if sys.platform == "win32":
        # Python 3.11 platform.machine() can run cmd /c ver on Windows.
        require(sysconfig.get_platform() == "win-amd64", "expected x64 Windows Python")
        return WINDOWS
    require(platform.machine().lower() in ("x86_64", "amd64"), "unsupported CPU")
    require(sys.platform == "linux" and platform.libc_ver()[0] == "glibc",
            "expected Linux GNU or Windows MSVC")
    return LINUX


def stem(value):
    require(matches(NAME, value) and not matches(r"con|prn|aux|nul|(?:com|lpt)[1-9]", value),
            f"invalid name or path: {value!r}")
    return value


def package_name(value):
    require(value != "std", "reserved package name std")
    return stem(value)


def digest(data):
    return sha256(data).hexdigest()


def encode(value):
    return (json.dumps(value, sort_keys=True, separators=(",", ":")) + "\n").encode()


def decode(data):
    def unique(pairs):
        obj = dict(pairs)
        require(len(obj) == len(pairs), "duplicate JSON key")
        return obj
    return json.loads(data.decode("utf-8"), object_pairs_hook=unique)


def keys(obj, expected, field):
    require(isinstance(obj, dict) and set(obj) == set(expected), f"invalid {field} keys")


def one(value, field):
    require(type(value) is int and value == 1, f"invalid {field}")


def library_names(report, target):
    notes = [line.split("native-static-libs:", 1)[1] for line in report.splitlines()
             if "native-static-libs:" in line]
    require(len(notes) == 1 and notes[0].strip(), "expected one native-static-libs report")
    names = {}
    pattern = rf"({LIB})\.lib" if target == WINDOWS else rf"-l({LIB})"
    for token in notes[0].split():
        match = re.fullmatch(pattern, token)
        require(match, f"unsupported linker requirement: {token}")
        names[match[1]] = None
    require(len(names) <= 64, "too many system_libraries")
    return list(names)


def check_path(path, native):
    if native:
        suffix = "lib" if host() == WINDOWS else "a"
        require(matches(rf"lib/{NAME}\.{suffix}", path), "invalid artifact path")
    else:
        require(matches(rf"(?:src/)?{NAME}\.yom", path), "invalid entry path")
    stem(path.split("/")[-1].split(".")[0])


def descriptor(raw, name):
    obj = decode(raw)
    fields = {"schema", "package", "abi_major", "target", "artifact", "exports"}
    if isinstance(obj, dict) and "system_libraries" in obj:
        fields.add("system_libraries")
    keys(obj, fields, "native.json")
    one(obj["schema"], "schema")
    one(obj["abi_major"], "abi_major")
    require(obj["package"] == name, "native package mismatch")
    target = host()
    require(obj["target"] == target, f"expected target {target}")
    libs = obj.get("system_libraries", [])
    require(isinstance(libs, list) and len(libs) <= 64
            and all(matches(LIB, item) for item in libs) and len(set(libs)) == len(libs),
            "invalid system_libraries")
    exports = obj["exports"]
    require(isinstance(exports, dict) and exports, "invalid exports")
    symbols = set()
    for export, spec in exports.items():
        require(matches(NAME, export), "invalid export name")
        keys(spec, {"symbol", "profile"}, "export")
        require(spec["profile"] == PROFILE, "unsupported profile")
        symbol = spec["symbol"]
        require(matches(r"yom_[a-z][a-z0-9_]*_v1_count", symbol), "invalid symbol")
        require(symbol not in symbols, f"duplicate symbol {symbol}")
        symbols.add(symbol)
    artifact = obj["artifact"]
    keys(artifact, {"path", "sha256"}, "artifact")
    check_path(artifact["path"], True)
    require(matches("[0-9a-f]{64}", artifact["sha256"]), "invalid artifact digest")
    return artifact, symbols


def load(read, version):
    """All paths are checked before passing them to a filesystem or transport."""
    files = {}

    def take(path, limit):
        data = read(path, limit)
        require(0 < len(data) <= limit, f"invalid size: {path}")
        files[path] = data
        return data

    doc = tomllib.loads(take("yom.toml", META).decode("utf-8"))
    native = "native" in doc
    keys(doc, {"schema_version", "package"} | ({"native"} if native else set()), "manifest")
    one(doc["schema_version"], "schema_version")
    package = doc["package"]
    keys(package, {"name", "version"} | (set() if native else {"entry"}), "package")
    name = package_name(package["name"])
    require(package["version"] == version, "tag and package version differ")
    symbols = set()
    if native:
        require(doc["native"] == {"descriptor": "native.json"}, "invalid native descriptor")
        artifact, symbols = descriptor(take("native.json", META), name)
        require(digest(take(artifact["path"], ARCHIVE)) == artifact["sha256"],
                "artifact digest mismatch")
    else:
        path = package["entry"]
        check_path(path, False)
        take(path, SOURCE).decode("utf-8")
    return name, files, symbols


def assemble(name, version, export, symbol, archive, report):
    package_name(name)
    require(matches(VERSION, version), "invalid version")
    target = host()
    path = f"lib/{name}." + ("lib" if target == WINDOWS else "a")
    files = {
        "yom.toml": (f'schema_version = 1\n\n[package]\nname = "{name}"\n'
                     f'version = "{version}"\n\n[native]\ndescriptor = "native.json"\n').encode(),
        "native.json": encode({
            "schema": 1, "abi_major": 1, "package": name, "target": target,
            "artifact": {"path": path, "sha256": digest(archive)},
            "exports": {export: {"profile": PROFILE, "symbol": symbol}},
            "system_libraries": library_names(report, target),
        }),
        path: archive,
    }
    return load(lambda key, limit: files[key], version)[1]
