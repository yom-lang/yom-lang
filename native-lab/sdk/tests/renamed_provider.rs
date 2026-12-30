#![no_std]

//! NI-02 renamed Rust provider: counts bytes under the second valid
//! symbol, `yom_wordcount_v1_count`. Same null/status behaviour as
//! the NI-01 Rust provider; proves the generated bindings are not
//! hardcoded to the bytecount symbol. Built directly with rustc
//! (`-C panic=abort`) as a staticlib for C consumers and as a
//! cdylib for std Rust consumers.

#[cfg(not(panic = "abort"))]
compile_error!("NI-02 renamed provider requires -C panic=abort to rustc");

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
#[export_name = "yom_wordcount_v1_count"]
pub unsafe extern "C" fn yom_wordcount_v1_count(
    data: *const u8,
    len: u64,
    out: *mut u64,
) -> i32 {
    if out.is_null() {
        return 1;
    }
    if data.is_null() && len != 0 {
        return 1;
    }
    // SAFETY: `out` is non-null here and the caller guarantees
    // 8-byte alignment, writability for one u64, and disjointness
    // from `[data, data + len)`. `*out` is never read and `data`
    // is never dereferenced or retained.
    unsafe {
        out.write(len);
    }
    0
}
