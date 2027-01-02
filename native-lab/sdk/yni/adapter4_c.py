"""C11 provider interface: opaque per-operation output, synchronous byte copies."""
from pathlib import Path
from schema4 import SLICES


def ctype(t):
    if t in ("bool", "optional"):
        return "uint8_t"
    if t in ("f32", "f64"):
        return "float" if t == "f32" else "double"
    return ("uint" if t.startswith("u") else "int") + t[1:] + "_t"


def param(i, t):
    if t in SLICES:
        return f"const uint8_t *x{i}, uint64_t n{i}"
    return f"{ctype(t)} x{i}"


def operation(i, op, header, source):
    out = f"YniOut{i}"
    writer = f"{out} *out"
    args = [param(j, t) for j, t in enumerate(op.inputs)]
    sig = ", ".join(args + [writer])
    header.extend([f"typedef struct {out} {out};",
                   f"#define yni_p{i} yni4provider_{op.symbol}",
                   f"/* provider.h must declare: int32_t yni_p{i}({sig}); */"])
    source.extend([f"struct {out} {{ uint8_t *p; }};",
                   # Check visible provider declaration BEFORE supplying a prototype.
                   f"static int32_t (*const call{i})({sig}) = yni_p{i};",
                   f"extern int32_t yni_p{i}({sig});"])

    def helper(method, params, code):
        symbol = f"yni_{method}{i}"
        decl = f"int32_t {symbol}({', '.join([writer] + params)})"
        header.extend([f"#define {symbol} yni4{method}_{op.symbol}", decl + ";"])
        source.extend([decl + " {", "    uint8_t *p = out->p;", *code, "}"])

    helper("domain", ["int32_t code", "const uint8_t *data", "uint64_t len"], [
        f"    if (len > {op.detail}) return 2;",
        "    if (!data && len) return 3;",
        "    memcpy(p+4, &code, 4);",
        "    p[1] = (uint8_t)(data != NULL);",
        "    if (data) { memcpy(p+8, &len, 8); if (len) memcpy(p+16, data, len); }",
        "    p[0] = 1; return 0;"])
    body = []
    for s in op.slots:
        x, n, off = f"x{s.index}", f"n{s.index}", s.offset
        if s.guards:
            body.append("    if (" + " && ".join(f"x{g}" for g in s.guards) + ") {")
        if s.kind in SLICES:
            body.extend([f"    if ({n} > {s.capacity}) return 2;",
                         f"    if ({n} && !{x}) return 3;"])
            if s.kind == "string":
                body.append(f"    if (!yni_utf8({x}, {n})) return 3;")
            body.extend([f"    memcpy(p+{off}, &{n}, 8);",
                         f"    if ({n}) memcpy(p+{off+8}, {x}, {n});"])
        else:
            if s.kind in ("bool", "optional"):
                body.append(f"    if ({x} > 1) return 3;")
            body.append(f"    memcpy(p+{off}, &{x}, sizeof({x}));")
        if s.guards:
            body.append("    }")
    helper("ok", [param(s.index, s.kind) for s in op.slots], body + ["    p[0] = 0; return 0;"])
    wire = ", ".join(args + ["uint8_t *frame"])
    source.extend([f"int32_t {op.symbol}({wire}) {{",
                   "    if (!frame || (uintptr_t)frame % 8) return 1;"])
    values = []
    for j, t in enumerate(op.inputs):
        values.append(f"x{j}")
        if t in SLICES:
            values.append(f"n{j}")
            source.extend([f"    if (!x{j}) return 1;", f"    if (n{j} > INT64_MAX) return 2;"])
            if t == "string":
                source.append(f"    if (!yni_utf8(x{j}, n{j})) return 1;")
        elif t == "bool":
            source.append(f"    if (x{j} > 1) return 1;")
    source.extend([f"    {out} out = {{frame}};",
                   f"    return call{i}({', '.join(values + ['&out'])});", "}"])


def render(package, operations, marker):
    header = ["#ifndef YNI4_BINDINGS_H", "#define YNI4_BINDINGS_H", "#include <stdint.h>"]
    source = ['#include "bindings.h"', '#include "provider.h"', "#include <string.h>",
              f'const unsigned char yni4plan_{package}[] = "{marker}";']
    if any("string" in p.inputs or any(s.kind == "string" for s in p.slots) for p in operations):
        source.append(Path(__file__).with_name("utf8.inc").read_text(encoding="ascii"))
    for i, op in enumerate(operations):
        operation(i, op, header, source)
    return {"bindings.h": "\n".join(header + ["#endif", ""]), "adapter.c": "\n".join(source + [""])}
