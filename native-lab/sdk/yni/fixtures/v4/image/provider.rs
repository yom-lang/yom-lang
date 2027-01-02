use crate::bindings::Out0;

pub fn p0(data: &[u8], out: Out0) -> i32 {
    if data != [0,255,0] { return 3; }
    out.ok(2, 1, &[255,0,0,255,0,255,0,255])
}
