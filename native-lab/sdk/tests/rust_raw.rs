//! NI-02 raw Rust consumer: the same seven NI-01 cases through the
//! generated binding's raw declaration.
//!
//! check.py stages this file next to the generated `binding.rs`, so
//! `mod binding;` loads the generated module. Prints NI-01 harness
//! lines; check.py compares them with the NI-01 JSON oracle:
//!   case=<name> status=<int> count=<value|absent> sentinel_preserved=<0|1>

mod binding;

use std::ptr;

const SENTINEL: u64 = 0xA5A5_A5A5_A5A5_A5A5;

fn report(name: &str, status: i32, out: u64) {
    if out == SENTINEL {
        println!("case={} status={} count=absent sentinel_preserved=1", name, status);
    } else {
        println!("case={} status={} count={} sentinel_preserved=0", name, status, out);
    }
}

fn run_case(name: &str, input: Result<&[u8], u64>) {
    let (data, len) = match input {
        Ok(bytes) => (bytes.as_ptr(), bytes.len() as u64),
        Err(null_len) => (ptr::null(), null_len),
    };
    let mut out = SENTINEL;
    // SAFETY: the local output is aligned and disjoint from the live
    // slice. Both providers check null inputs and retain no pointers.
    let status = unsafe { binding::yom_bytecount_v1_count(data, len, &mut out) };
    report(name, status, out);
}

fn main() {
    let empty = [0u8; 1];
    let abc = [0x61u8, 0x62, 0x63];
    // UTF-8 for "café": 63 61 66 C3 A9 (e-acute is two bytes).
    let cafe = [0x63u8, 0x61, 0x66, 0xC3, 0xA9];
    let embedded_zero = [0x61u8, 0x00, 0x62];

    run_case("empty", Ok(&empty[..0]));
    run_case("abc", Ok(&abc));
    run_case("cafe_utf8", Ok(&cafe));
    run_case("embedded_zero", Ok(&embedded_zero));
    run_case("null_empty", Err(0));
    run_case("null_nonempty", Err(3));

    // Null output: the sentinel control slot is not passed along.
    let control = SENTINEL;
    // SAFETY: the array lives through the call and null output is
    // explicitly handled by the NI-01 providers without a write.
    let status = unsafe {
        binding::yom_bytecount_v1_count(abc.as_ptr(), abc.len() as u64, ptr::null_mut())
    };
    report("null_output", status, control);
}
