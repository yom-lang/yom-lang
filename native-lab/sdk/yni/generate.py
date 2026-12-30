"""Explicit, offline ADR-036 adapter generator. No compiler or build invocation."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import tempfile


RESERVED = set("""
auto break case char const continue default do double else enum extern float for goto
if inline int long register restrict return short signed sizeof static struct switch
typedef union unsigned void volatile while as async await crate dyn false fn impl in
let loop match mod move mut pub ref self super trait true type unsafe use where
abstract become box final macro override priv typeof unsized virtual yield try main
intptr_t uintptr_t intmax_t uintmax_t
""".split())


def identifier(name):
    return (isinstance(name, str) and re.fullmatch("[a-z][a-z0-9_]*", name)
            and name not in RESERVED and not name.startswith(("yni_", "yom_"))
            and not re.fullmatch(r"u?int(?:_fast|_least)?[0-9]+_t", name))


def unique(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError(f"duplicate key {key!r}")
        obj[key] = value
    return obj


def validate(text):
    doc = json.loads(text, object_pairs_hook=unique)
    policies = {"schema": 2, "abi_major": 1, "ownership": "read_call_only", "panic": "abort"}
    if not isinstance(doc, dict) or set(doc) != set(policies) | {"package", "exports"}:
        raise ValueError("wrong description fields")
    for key, expected in policies.items():
        if type(doc[key]) is not type(expected) or doc[key] != expected:
            raise ValueError(f"expected {key} = {expected!r}")
    package, exports = doc["package"], doc["exports"]
    if not identifier(package) or not isinstance(exports, dict) or not exports:
        raise ValueError("invalid package or empty exports")
    for name, spec in exports.items():
        if not identifier(name) or not isinstance(spec, dict) or set(spec) != {"symbol", "profile"}:
            raise ValueError(f"invalid export {name!r}")
        if spec["symbol"] != f"yni_{package}_v1_{name}":
            raise ValueError(f"wrong symbol for {name}")
        params = spec["profile"]
        if (not isinstance(params, list) or not 1 <= len(params) <= 4
                or any(t not in ("int", "string") for t in params)):
            raise ValueError(f"invalid profile for {name}")
    return {k: doc[k] for k in ("schema", "abi_major", "package", "exports")}


def c_adapter(name, symbol, profile):
    params, args = [], []
    checks = ["    if (!_out) return 1;"]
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
                f"    if (!{arg} || !yni_utf8({arg}, {size})) return 1;",
            ])
    params.append("int64_t *_out")
    signature = ", ".join(params)
    # Reference before redeclaration: even an omitted header declaration must fail.
    return f"""
static int32_t (*const yni_0_call_{name})({signature}) = &{name};
extern int32_t {name}({signature});
int32_t {symbol}({signature}) {{
{chr(10).join(checks)}
    int64_t _value = 0;
    int32_t _status = yni_0_call_{name}({', '.join(args)}, &_value);
    if (!_status) *_out = _value;
    return _status;
}}
"""


def rust_adapter(name, symbol, profile):
    params, types, args = [], [], []
    checks = ["    if _out.is_null() { return 1; }"]
    for i, kind in enumerate(profile):
        arg, size = f"_a{i}", f"_n{i}"
        args.append(arg)
        if kind == "int":
            params.append(f"{arg}: i64")
            types.append("i64")
        else:
            params.extend([f"{arg}: *const u8", f"{size}: u64"])
            types.append("&str")
            checks.append(f"""    let {arg} = if {size} == 0 {{
        ""
    }} else {{
        if {size} > isize::MAX as u64 {{ return 2; }}
        if {arg}.is_null() {{ return 1; }}
        // SAFETY: caller guarantees a stable readable range; checked non-null and size.
        let _bytes = unsafe {{ core::slice::from_raw_parts({arg}, {size} as usize) }};
        match core::str::from_utf8(_bytes) {{ Ok(_s) => _s, Err(_) => return 1 }}
    }};""")
    params.append("_out: *mut i64")
    return f"""
/// # Safety
/// Each non-null, in-range input must be initialized, readable and immutable
/// in one allocation for the call. Non-null output must be aligned, writable
/// for one i64 and disjoint from all input bytes.
#[no_mangle]
pub unsafe extern "C" fn {symbol}({', '.join(params)}) -> i32 {{
{chr(10).join(checks)}
    let _call: fn({', '.join(types)}) -> Result<i64, i32> = provider::{name};
    match _call({', '.join(args)}) {{
        Ok(_value) => {{
            // SAFETY: checked non-null; alignment, exclusivity and space are caller obligations.
            unsafe {{ _out.write(_value) }};
            0
        }}
        Err(0) => 3,
        Err(_code) => _code,
    }}
}}
"""


def render(doc):
    c = ['#include <stdint.h>\n#include "provider.h"\n']
    rust = []
    exports = doc["exports"]
    if any("string" in spec["profile"] for spec in exports.values()):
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
        publish(render(validate(options.description.read_text(encoding="utf-8"))), options.destination)
    except (ValueError, OSError, RecursionError) as error:
        parser.exit(1, f"yni: {error}\n")
