use crate::bindings::Out0;

pub fn p0(id: i32, out: Out0) -> i32 {
    match id {
        0 => out.ok(404, &[]),
        1 => out.domain(1, None),
        2 => out.domain(987, Some(&[0, 255])),
        3 => 3,
        4 => out.ok(99, &[]),
        5 => out.ok(600, &[]),
        6 => -1,
        _ => 1,
    }
}
