use std::sync::atomic::{AtomicU8, Ordering};

pub fn echo(bytes: &[u8], dst: &mut [u8]) -> Result<usize, i32> {
    dst.get_mut(..bytes.len()).ok_or(2)?.copy_from_slice(bytes);
    Ok(bytes.len())
}

pub fn text(s: &str, dst: &mut [u8]) -> Result<usize, i32> {
    echo(s.as_bytes(), dst)
}

pub fn probe(op: i64, s: &str, b: &[u8], last: i64, dst: &mut [u8]) -> Result<usize, i32> {
    static CALLS: AtomicU8 = AtomicU8::new(0);
    let count = CALLS.fetch_add(1, Ordering::Relaxed) + 1;
    dst[0] = 255;
    if last != -7 { return Err(1); }
    match op {
        0 => text(s, dst),
        1 => echo(b, dst),
        2 => Ok(dst.len() + 1),
        3 => Err(0),
        4 => Err(1),
        5 => Err(-8),
        6 => { dst[0] = count; Ok(1) }
        _ => Err(2),
    }
}
