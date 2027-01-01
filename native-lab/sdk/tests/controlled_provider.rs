#![no_std]

//! NI-02 controlled Rust provider for checked-caller tests.
//!
//! Built directly with rustc as a cdylib with `-C panic=abort`, so a
//! std consumer does not link this crate's panic handler statically.
//! The mode is selected with exactly one cfg flag:
//!   ni02_ctl_status1:   status 1, no output written
//!   ni02_ctl_unknown:   unknown failure status 42, no output written
//!   ni02_ctl_max:       status 0, writes INT64_MAX (as u64)
//!   ni02_ctl_over:      status 0, writes INT64_MAX + 1 for small
//!                       input (range error in the checked caller)
//! The provider ignores the input bytes.

#[cfg(not(panic = "abort"))]
compile_error!("NI-02 controlled provider requires -C panic=abort to rustc");

#[cfg(not(any(
    ni02_ctl_status1,
    ni02_ctl_unknown,
    ni02_ctl_max,
    ni02_ctl_over
)))]
compile_error!("NI-02 controlled provider requires exactly one ni02_ctl_* cfg");

#[cfg(ni02_ctl_status1)]
const MODE: i32 = 1;
#[cfg(ni02_ctl_unknown)]
const MODE: i32 = 2;
#[cfg(ni02_ctl_max)]
const MODE: i32 = 3;
#[cfg(ni02_ctl_over)]
const MODE: i32 = 4;

extern "C" {
    /// Calls the C library `abort` function, which never returns.
    fn abort() -> !;
}

#[panic_handler]
fn ni02_terminal_panic(_info: &core::panic::PanicInfo) -> ! {
    // SAFETY: `abort` never returns, so this handler cannot unwind
    // across the C ABI and no Rust cleanup runs after the call.
    unsafe { abort() }
}

/// # Safety
/// Non-null output must be aligned, exclusively writable for one u64 and
/// disjoint from the input throughout the call. No pointers are retained.
#[export_name = "yom_bytecount_v1_count"]
pub unsafe extern "C" fn controlled_count(
    data: *const u8,
    len: u64,
    out: *mut u64,
) -> i32 {
    let _ = (data, len);
    if out.is_null() {
        return 1;
    }
    match MODE {
        1 => 1,
        2 => 42,
        3 => {
            // SAFETY: `out` is non-null here and the caller guarantees
            // 8-byte alignment and writability for one u64.
            unsafe { out.write(i64::MAX as u64) };
            0
        }
        _ => {
            // SAFETY: same caller guarantees as the max case above.
            unsafe { out.write((i64::MAX as u64) + 1) };
            0
        }
    }
}
