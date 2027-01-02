"""Rust 2021 adapter. Provider is a sibling module, not inside the unsafe boundary."""
from schema4 import SLICES


def rust(t):
    return {"optional": "bool", "buffer": "&[u8]", "string": "&str"}.get(t, t)


def operation(i, op):
    params, types, args, checks = [], [], [], []
    for j, t in enumerate(op.inputs):
        x, n = f"x{j}", f"n{j}"
        types.append(rust(t))
        args.append(x)
        if t in SLICES:
            params.extend([f"{x}: *const u8", f"{n}: u64"])
            checks.extend([f"if {x}.is_null() {{ return 1; }}",
                           f"if {n} > isize::MAX as u64 {{ return 2; }}",
                           "// SAFETY: checked pointer and length; caller loans initialized bytes.",
                           f"let {x} = unsafe {{ core::slice::from_raw_parts({x}, {n} as usize) }};"])
            if t == "string":
                checks.append(f"let Ok({x}) = core::str::from_utf8({x}) else {{ return 1; }};")
        elif t == "bool":
            params.append(f"{x}: u8")
            checks.extend([f"if {x} > 1 {{ return 1; }}", f"let {x} = {x} != 0;"])
        else:
            params.append(f"{x}: {t}")
    params.append("frame: *mut u8")
    args.append(f"Out{i}(frame)")
    types.append(f"Out{i}<'_>")
    success = ["self"]
    body = []
    for s in op.slots:
        x, off = f"x{s.index}", s.offset
        success.append(f"{x}: {rust(s.kind)}")
        if s.guards:
            body.append("if " + " && ".join(f"x{g}" for g in s.guards) + " {")
        if s.kind in SLICES:
            if s.kind == "string":
                body.append(f"let {x} = {x}.as_bytes();")
            body.extend([f"if {x}.len() > {s.capacity} {{ return 2; }}",
                         f"self.0[{off}..{off+8}].copy_from_slice(&({x}.len() as u64).to_le_bytes());",
                         f"self.0[{off+8}..{off+8}+{x}.len()].copy_from_slice({x});"])
        elif s.kind in ("bool", "optional"):
            body.append(f"self.0[{off}] = {x} as u8;")
        else:
            body.append(f"self.0[{off}..{off+int(s.kind[1:])//8}].copy_from_slice(&{x}.to_le_bytes());")
        if s.guards:
            body.append("}")
    return f"""
pub struct Out{i}<'a>(&'a mut [u8]);
impl Out{i}<'_> {{
    pub fn ok({', '.join(success)}) -> i32 {{
        {chr(10).join(body)}
        self.0[0] = 0;
        0
    }}
    pub fn domain(self, code: i32, detail: Option<&[u8]>) -> i32 {{
        if let Some(data) = detail {{
            if data.len() > {op.detail} {{ return 2; }}
            self.0[8..16].copy_from_slice(&(data.len() as u64).to_le_bytes());
            self.0[16..16+data.len()].copy_from_slice(data);
        }}
        self.0[4..8].copy_from_slice(&code.to_le_bytes());
        self.0[1] = detail.is_some() as u8;
        self.0[0] = 1;
        0
    }}
}}
/// # Safety
/// Caller loans live, immutable single-allocation inputs (dummy byte for
/// empty) and a disjoint exclusive initialized {op.size}-byte frame until return.
#[no_mangle]
pub unsafe extern "C" fn {op.symbol}({', '.join(params)}) -> i32 {{
    if frame.is_null() || frame as usize % 8 != 0 {{ return 1; }}
    {chr(10).join(checks)}
    // SAFETY: caller owns the initialized allocation and grants exclusive access.
    let frame = unsafe {{ core::slice::from_raw_parts_mut(frame, {op.size}) }};
    let call: fn({', '.join(types)}) -> i32 = super::provider::p{i};
    call({', '.join(args)})
}}
"""


def render(package, operations, marker):
    return f"""mod provider;
#[used]
#[export_name = "yni4plan_{package}"]
pub static PLAN: [u8; {len(marker)+1}] = *b"{marker}\\0";
pub mod bindings {{
""" + "".join(operation(i, op) for i, op in enumerate(operations)) + "}\n"
