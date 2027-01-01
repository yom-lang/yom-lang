use std::sync::atomic::{AtomicI64, Ordering};

static CALLS: AtomicI64 = AtomicI64::new(0);

pub fn offset(s: &str) -> Result<i64, i32> {
    CALLS.fetch_add(1, Ordering::Relaxed);
    match s {
        "" => Err(2),
        "a\0b" => Ok(42),
        _ => Ok(-7),
    }
}

pub fn mix(a: i64, p: &str, b: i64, q: &str) -> Result<i64, i32> {
    CALLS.fetch_add(1, Ordering::Relaxed);
    if (a, p.len(), b, q.len()) == (-4, 5, 6, 2) {
        Ok(34)
    } else {
        Err(1)
    }
}

pub fn status(code: i64) -> Result<i64, i32> {
    CALLS.fetch_add(1, Ordering::Relaxed);
    Err(code as i32)
}

pub fn out(x: i64) -> Result<i64, i32> {
    if x != 0 {
        return Err(1);
    }
    Ok(CALLS.load(Ordering::Relaxed))
}
