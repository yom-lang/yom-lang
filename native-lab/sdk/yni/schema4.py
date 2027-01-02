"""ADR-048 validation and shared byte layout. Never inspect a provider."""
from dataclasses import dataclass
import hashlib
import json
import re

SCALAR = set("i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 bool".split())
SLICES = {"buffer", "string"}
RESERVED = SCALAR | SLICES | set("""
int usize float void Self Option Result InputError ConversionError FloatConversionError
JsonError FileError EnvError ProcessError Termination Arguments ProcessOutput JsonValue
Child Copy Clone Transfer ShareSafe Equatable Hashable Ordered Iterator Display List Map
Set NativeFailure NativeFailureKind
""".split())


def require(ok, path):
    if not ok:
        raise ValueError(f"invalid field {path}")


class Pairs(list):
    """Keep duplicates until we can report their containing path."""


def unpack(value, path="", depth=1):
    if isinstance(value, Pairs):
        require(depth <= 32, path or "document")
        result = {}
        for key, child in value:
            at = f"{path}.{key}" if path else key
            if key in result:
                raise ValueError(f"duplicate key {at!r}")
            result[key] = unpack(child, at, depth + 1)
        return result
    if isinstance(value, list):
        require(depth <= 32, path)
        return [unpack(v, f"{path}[{i}]", depth + 1) for i, v in enumerate(value)]
    return value


def exact(obj, path, keys):
    require(isinstance(obj, dict), path or "document")
    diff = set(keys.split()) ^ obj.keys()
    if diff:
        raise ValueError(f"unexpected or missing field {path + '.' if path else ''}{min(diff)}")


def capacity(n, limit, path):
    require(type(n) is int and 0 <= n <= limit, path)
    return n


def align(n):
    return (n + 7) & ~7


@dataclass(frozen=True)
class Slot:
    index: int
    kind: str
    offset: int
    capacity: int
    guards: tuple


@dataclass(frozen=True)
class Plan:
    symbol: str
    inputs: tuple
    slots: tuple
    detail: int
    size: int


def plans(doc, keywords):
    def name(s, path, public=False):
        pattern = "[a-z][a-z0-9_]*" if public else "[A-Za-z_][A-Za-z0-9_]*"
        require(isinstance(s, str) and re.fullmatch(pattern, s) and s not in keywords, path)
        return s

    def members(items, path, inputs=False):
        require(isinstance(items, list) and (inputs or items), path)
        seen = set()
        for i, item in enumerate(items):
            at = f"{path}[{i}]"
            exact(item, at, "name mode type" if inputs else "name type")
            key = name(item["name"], at + ".name")
            require(key not in seen, at + ".name")
            seen.add(key)
            if inputs:
                require(item["mode"] == "read", at + ".mode")
            yield item["type"], at + ".type"

    exact(doc, "", "schema abi_major ownership panic package exports")
    for k, v in dict(schema=4, abi_major=1, ownership="read_call_only", panic="abort").items():
        require(type(doc[k]) is type(v) and doc[k] == v, k)
    package = name(doc["package"], "package", True)
    exports = doc["exports"]
    require(isinstance(exports, dict) and 1 <= len(exports) <= 256, "exports")
    records = {}
    for key in sorted(exports):
        path = "exports." + key
        name(key, path, True)
        op = exports[key]
        exact(op, path, "symbol inputs result detail_capacity")
        require(op["symbol"] == f"yni4_{package}_v1_{key}", path + ".symbol")
        args = []
        words = 1
        for t, at in members(op["inputs"], path + ".inputs", True):
            require(isinstance(t, str) and t in SCALAR | SLICES, at)
            words += 2 if t in SLICES else 1
            require(words <= 32, at)
            args.append(t)
        detail = capacity(op["detail_capacity"], 65536, path + ".detail_capacity")
        cursor = align(16 + detail)
        slots = []

        def walk(t, at, depth=1, guards=(), parents=()):
            nonlocal cursor
            require(depth <= 8, at)
            cap = 0
            if isinstance(t, str):
                if t == "void" and depth == 1:
                    return
                require(t in SCALAR, at)
                kind = t
            elif isinstance(t, dict) and "record" in t:
                exact(t, at, "record fields")
                r = name(t["record"], at + ".record")
                require(r not in RESERVED and r not in exports and r not in parents, at + ".record")
                for child, field in members(t["fields"], at + ".fields"):
                    walk(child, field, depth + 1, guards, parents + (r,))
                require(records.setdefault(r, t) == t, at + ".record")
                return
            elif isinstance(t, dict) and "optional" in t:
                exact(t, at, "optional")
                kind = "optional"
            else:
                exact(t, at, "slice capacity")
                kind = t["slice"]
                require(isinstance(kind, str) and kind in SLICES, at + ".slice")
                cap = capacity(t["capacity"], 16777216, at + ".capacity")
            index = len(args) + len(slots)
            end = align(cursor + 8 + cap)
            require(index < 64 and end <= 33554432, at)
            slots.append(Slot(index, kind, cursor, cap, guards))
            cursor = end
            if kind == "optional":
                walk(t["optional"], at + ".optional", depth + 1, guards + (index,), parents)

        walk(op["result"], path + ".result")
        yield Plan(op["symbol"], tuple(args), tuple(slots), detail, cursor)


def canonical(doc):
    return json.dumps(doc, sort_keys=True, separators=(",", ":")) + "\n"


def generate(raw, keywords):
    pairs = json.loads(raw.decode("utf-8"), object_pairs_hook=Pairs)
    if not isinstance(pairs, Pairs) or not any(k == "schema" and v == 4 for k, v in pairs):
        return None  # Preserve legacy diagnostics and rendering.
    require(len(raw) <= 1048576, "document")
    doc = unpack(pairs)
    operations = tuple(plans(doc, keywords))
    digest = hashlib.sha256(canonical(doc).encode("ascii")).hexdigest()
    marker = "YNI4-PLAN:" + digest
    import adapter4_c
    import adapter4_rust
    files = adapter4_c.render(doc["package"], operations, marker)
    files["adapter.rs"] = adapter4_rust.render(doc["package"], operations, marker)
    files["exports.json"] = canonical({k: doc[k] for k in ("abi_major", "exports", "package", "schema")})
    return files
