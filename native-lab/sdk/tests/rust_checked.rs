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
    show("empty", unsafe { binding::binding_count(&[]) });
    show("abc", unsafe { binding::binding_count(b"abc") });
    // UTF-8 for "café": 63 61 66 C3 A9 (e-acute is two bytes).
    show("cafe_utf8", unsafe { binding::binding_count(&[0x63, 0x61, 0x66, 0xC3, 0xA9]) });
    show("embedded_zero", unsafe { binding::binding_count(&[0x61, 0x00, 0x62]) });
}
