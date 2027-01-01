//! NI-02 checked Rust consumer.
//!
//! check.py stages this file next to the generated `binding.rs`, so
//! `mod binding;` loads the generated module. Prints observations
//! only; check.py compares them with the expected table for the
//! linked provider:
//!   case=<name> result=ok count=<value>
//!   case=<name> result=err error=<Variant> count=absent

mod binding;

fn show(name: &str, result: Result<i64, binding::Error>) {
    match result {
        Ok(count) => println!("case={} result=ok count={}", name, count),
        Err(error) => println!("case={} result=err error={:?} count=absent", name, error),
    }
}

fn main() {
    for (name, bytes) in [
        ("empty", &[][..]),
        ("abc", b"abc"),
        ("cafe_utf8", "café".as_bytes()),
        ("embedded_zero", b"a\0b"),
    ] {
        // SAFETY: the runner links only the fixture providers. They
        // borrow for this call, write only on success and cannot unwind.
        show(name, unsafe { binding::binding_count(bytes) });
    }
}
