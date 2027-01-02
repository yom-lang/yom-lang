use crate::bindings::*;

pub fn p0(o: Out0) -> i32 { o.ok(true, 1.5, "AB") }
pub fn p1(id: i32, text: &str, o: Out1) -> i32 {
    if text != "a\0b" { return 3; }
    match id {
        14 => o.domain(1, None),
        15 => o.domain(987, Some(&[0,255])),
        16 => o.domain(987, Some(&[])),
        17 => o.domain(987, Some(&[0;9])),
        18..=20 => id-17,
        21 => -1,
        22 => o.ok(true, "A", "B", true, "long"),
        _ => o.ok(true, "A", "B", id!=0, if id==1 { "" } else { text }),
    }
}
