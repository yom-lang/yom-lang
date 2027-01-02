"""Explicit, offline ADR-036/038/048 adapter generator. No compiler or build invocation."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import tempfile


# Frozen normative sets (names.md sections 2.2 and 5). These are
# deliberately not read from names.json or the local lexer at run
# time: the corpus in names.json is a test-only mirror checked by
# both suites, and the 31-word Yom set applies on every branch.
YOM_KEYWORDS = set("""
import pub fn test let var return assert if else while break continue and or not true
false requires ensures invariant old struct enum mut self match case trait impl extends
""".split())

C_PROVIDER_KEYWORDS = set("""
auto break case char const continue default do double else enum extern float for goto if
inline int long register restrict return short signed sizeof static struct switch typedef
union unsigned void volatile while
""".split())

RUST_PROVIDER_KEYWORDS = set("""
as async await crate dyn false fn impl in let loop match mod move mut pub ref self super
trait true type unsafe use where abstract become box final macro override priv typeof
unsized virtual yield try main
""".split())

RESERVED_TYPEDEF_NAMES = {"intptr_t", "uintptr_t", "intmax_t", "uintmax_t"}
RESERVED_PREFIXES = ("yni_", "yni3_", "yom_")


def callable_name_error(field, name, noun):
    """First rejection reason for a package/export name, or None.

    Precedence is fixed: invalid name shape, Yom keyword, reserved
    prefix, reserved typedef, C provider keyword, Rust provider
    keyword. Names are preserved verbatim; nothing is renamed.
    """
    if not isinstance(name, str) or not re.fullmatch("[a-z][a-z0-9_]*", name):
        return (f"field `{field}` `{name}` is not a valid {noun} name "
                "(invalid name shape: [a-z][a-z0-9_]*)")
    if name in YOM_KEYWORDS:
        return (f"field `{field}`: {noun} `{name}` is not a callable Yom name "
                f"(Yom keyword `{name}`); publish a new descriptor with a "
                f"renamed {noun}, a regenerated provider symbol and provider "
                "function; no alias was created")
    if name.startswith(RESERVED_PREFIXES):
        return f"field `{field}` `{name}` uses a reserved prefix (yni_, yni3_, yom_)"
    if name in RESERVED_TYPEDEF_NAMES or re.fullmatch(r"u?int(?:_fast|_least)?[0-9]+_t", name):
        return (f"field `{field}` `{name}` is a reserved typedef name "
                "(u?int(_fast|_least)?[0-9]+_t, intptr_t, uintptr_t, "
                "intmax_t or uintmax_t)")
    if name in C_PROVIDER_KEYWORDS:
        return f"field `{field}` `{name}` is a C provider keyword"
    if name in RUST_PROVIDER_KEYWORDS:
        return f"field `{field}` `{name}` is a Rust provider keyword"
    return None


def check_callable_name(field, name, noun):
    error = callable_name_error(field, name, noun)
    if error:
        raise ValueError(error)


def unique(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError(f"duplicate key {key!r}")
        obj[key] = value
    return obj


def validate(text):
    doc = json.loads(text, object_pairs_hook=unique)
    owned = isinstance(doc, dict) and doc.get("schema") == 3
    policies = {"schema": 3 if owned else 2, "abi_major": 1, "ownership": "read_call_only", "panic": "abort"}
    if not isinstance(doc, dict) or set(doc) != set(policies) | {"package", "exports"}:
        raise ValueError("wrong description fields")
    for key, expected in policies.items():
        if type(doc[key]) is not type(expected) or doc[key] != expected:
            raise ValueError(f"expected {key} = {expected!r}")
    package, exports = doc["package"], doc["exports"]
    if not isinstance(exports, dict) or not exports:
        raise ValueError("field `exports` must be a nonempty object")
    check_callable_name("package", package, "package")
    fields = {"symbol", "profile", "result", "capacity"} if owned else {"symbol", "profile"}
    kinds = ("int", "string", "buffer") if owned else ("int", "string")
    prefix = "yni3" if owned else "yni"
    # Semantic validation and the accepted projection follow sorted
    # export names, so JSON key order cannot change the first error
    # or any output byte. Profile arrays keep their given order.
    ordered_exports = {}
    for name in sorted(exports):
        spec = exports[name]
        check_callable_name(f"exports.{name}", name, "export")
        if not isinstance(spec, dict) or set(spec) != fields:
            raise ValueError(f"invalid export {name!r}")
        if spec["symbol"] != f"{prefix}_{package}_v1_{name}":
            raise ValueError(f"wrong symbol for {name}")
        if owned and (spec["result"] not in ("string", "buffer")
                      or type(spec["capacity"]) is not int
                      or not 1 <= spec["capacity"] <= 16777216):
            raise ValueError(f"invalid output for {name}")
        params = spec["profile"]
        if (not isinstance(params, list) or not 1 <= len(params) <= 4
                or any(t not in kinds for t in params)):
            raise ValueError(f"invalid profile for {name}")
        ordered_exports[name] = spec
    return {"schema": doc["schema"], "abi_major": doc["abi_major"],
            "package": package, "exports": ordered_exports}


def c_adapter(name, symbol, profile, result=None, capacity=None):
    params, args = [], []
    checks = ["    if (!_out) return 1;"]
    if result:
        checks.extend(["    if (!_dst) return 1;", f"    if (_cap != {capacity}) return 2;"])
    for i, kind in enumerate(profile):
        arg, size = f"_a{i}", f"_n{i}"
        args.append(arg)
        if kind == "int":
            params.append(f"int64_t {arg}")
        else:
            params.extend([f"const uint8_t *{arg}", f"uint64_t {size}"])
            args.append(size)
            checks.extend([
                f"    if ({size} > INT64_MAX) return 2;",
                f'    if (!{size}) {arg} = (const uint8_t *)"";',
                (f"    if (!{arg} || !yni_utf8({arg}, {size})) return 1;" if kind == "string"
                 else f"    if (!{arg}) return 1;"),
            ])
    if result:
        params.extend(["uint8_t *_dst", "uint64_t _cap", "uint64_t *_out"])
        args.extend(["_dst", "_cap"])
        finish = """    if (_status) return (_status == 1 || _status == 2) ? _status : 3;
    if (_value > _cap) return 3;
"""
        if result == "string":
            finish += "    if (!yni_utf8(_dst, _value)) return 3;\n"
        finish += "    *_out = _value;\n    return 0;"
    else:
        params.append("int64_t *_out")
        finish = "    if (!_status) *_out = _value;\n    return _status;"
    signature = ", ".join(params)
    # Reference before redeclaration: even an omitted header declaration must fail.
    return f"""
static int32_t (*const yni_0_call_{name})({signature}) = &{name};
extern int32_t {name}({signature});
int32_t {symbol}({signature}) {{
{chr(10).join(checks)}
    {"uint64_t _value = UINT64_MAX" if result else "int64_t _value = 0"};
    int32_t _status = yni_0_call_{name}({', '.join(args)}, &_value);
{finish}
}}
"""


def rust_adapter(name, symbol, profile, result=None, capacity=None):
    params, types, args = [], [], []
    checks = ["    if _out.is_null() { return 1; }"]
    if result:
        checks.extend(["    if _dst.is_null() { return 1; }",
                       f"    if _cap != {capacity} {{ return 2; }}"])
    for i, kind in enumerate(profile):
        arg, size = f"_a{i}", f"_n{i}"
        args.append(arg)
        if kind == "int":
            params.append(f"{arg}: i64")
            types.append("i64")
        else:
            params.extend([f"{arg}: *const u8", f"{size}: u64"])
            types.append("&str" if kind == "string" else "&[u8]")
            convert = ("match core::str::from_utf8(_bytes) { Ok(_s) => _s, Err(_) => return 1 }"
                       if kind == "string" else "_bytes")
            checks.append(f"""    let {arg} = if {size} == 0 {{
        {'""' if kind == "string" else '&[]'}
    }} else {{
        if {size} > isize::MAX as u64 {{ return 2; }}
        if {arg}.is_null() {{ return 1; }}
        // SAFETY: caller guarantees a stable readable range; checked non-null and size.
        let _bytes = unsafe {{ core::slice::from_raw_parts({arg}, {size} as usize) }};
        {convert}
    }};""")
    if result:
        params.extend(["_dst: *mut u8", "_cap: u64", "_out: *mut u64"])
        types.append("&mut [u8]")
        args.append("_dst")
        checks.append("""    // SAFETY: checked bound; caller guarantees initialized exclusive scratch.
    let _dst = unsafe { core::slice::from_raw_parts_mut(_dst, _cap as usize) };""")
        validate = "            if _value > _dst.len() { return 3; }\n"
        if result == "string":
            validate += "            if core::str::from_utf8(&_dst[.._value]).is_err() { return 3; }\n"
        errors = "Err(_code @ (1 | 2)) => _code,\n        Err(_) => 3,"
    else:
        params.append("_out: *mut i64")
        validate = ""
        errors = "Err(0) => 3,\n        Err(_code) => _code,"
    return f"""
/// # Safety
/// Each non-null, in-range input must be initialized, readable and immutable
/// in one allocation for the call. Non-null output must be aligned, writable
/// for one 64-bit word and disjoint from all input bytes. Where present,
/// scratch is initialized in one allocation, exclusive and disjoint from both.
#[no_mangle]
pub unsafe extern "C" fn {symbol}({', '.join(params)}) -> i32 {{
{chr(10).join(checks)}
    let _call: fn({', '.join(types)}) -> Result<{"usize" if result else "i64"}, i32> = provider::{name};
    match _call({', '.join(args)}) {{
        Ok(_value) => {{
{validate}            // SAFETY: checked non-null; alignment, exclusivity and space are caller obligations.
            unsafe {{ _out.write({"_value as u64" if result else "_value"}) }};
            0
        }}
        {errors}
    }}
}}
"""


def render(doc):
    c = ['#include <stdint.h>\n#include "provider.h"\n']
    rust = []
    exports = doc["exports"]
    if any("string" in spec["profile"] or spec.get("result") == "string" for spec in exports.values()):
        c.append(Path(__file__).with_name("utf8.inc").read_text(encoding="utf-8"))
    for name in sorted(exports):
        spec = exports[name]
        c.append(c_adapter(name, **spec))
        rust.append(rust_adapter(name, **spec))
    return {"adapter.c": "".join(c), "adapter.rs": "".join(rust),
            "exports.json": json.dumps(doc, sort_keys=True, indent=2) + "\n"}


def publish(files, dest):
    if os.path.lexists(dest):
        raise ValueError("destination already exists")
    stage = Path(tempfile.mkdtemp(dir=dest.parent))
    try:
        for name, text in files.items():
            (stage / name).write_bytes(text.encode("utf-8"))
        stage.rename(dest)
    except BaseException:
        shutil.rmtree(stage)
        raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("description", type=Path)
    parser.add_argument("destination", type=Path)
    options = parser.parse_args()
    try:
        import schema4
        raw = options.description.read_bytes()
        files = schema4.generate(raw, YOM_KEYWORDS)
        if files is None:
            files = render(validate(raw.decode("utf-8")))
        publish(files, options.destination)
    except (ValueError, OSError, RecursionError) as error:
        parser.exit(1, f"yni: {error}\n")
