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

fn run_case(name: &str, data: *const u8, len: u64) {
    let mut out = SENTINEL;
    let status = unsafe { binding::yom_bytecount_v1_count(data, len, &mut out) };
    report(name, status, out);
}

fn main() {
    let empty = [0u8; 1];
    let abc = [0x61u8, 0x62, 0x63];
    // UTF-8 for "café": 63 61 66 C3 A9 (e-acute is two bytes).
    let cafe = [0x63u8, 0x61, 0x66, 0xC3, 0xA9];
    let embedded_zero = [0x61u8, 0x00, 0x62];

    run_case("empty", empty.as_ptr(), 0);
    run_case("abc", abc.as_ptr(), abc.len() as u64);
    run_case("cafe_utf8", cafe.as_ptr(), cafe.len() as u64);
    run_case("embedded_zero", embedded_zero.as_ptr(), embedded_zero.len() as u64);
    run_case("null_empty", ptr::null(), 0);
    run_case("null_nonempty", ptr::null(), 3);

    // Null output: the sentinel control slot is not passed along.
    let control = SENTINEL;
    let status = unsafe { binding::yom_bytecount_v1_count(abc.as_ptr(), abc.len() as u64, ptr::null_mut()) };
    report("null_output", status, control);
}
