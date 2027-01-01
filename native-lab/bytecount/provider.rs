#![no_std]

//! Rust provider for NI-01.
//!
//! Built directly with rustc as a staticlib with `-C panic=abort`.
//! Exports `yom_bytecount_v1_count`, or only `yom_bytecount_v2_count`
//! when built with `--cfg ni01_v2_only` for the negative-link fixture.
//! The crate is `no_std` so the static library needs no matching std
//! CRT or extra native libraries on either host.

#[cfg(not(panic = "abort"))]
compile_error!("NI-01 bytecount provider requires panic=abort (pass -C panic=abort to rustc)");

extern "C" {
    /// Calls the C library `abort` function, which never returns.
    ///
    /// # Safety
    ///
    /// Calling this function is unsafe: it terminates the process
    /// immediately without running destructors or unwinding.
    fn abort() -> !;
}

#[panic_handler]
fn ni01_terminal_panic(_info: &core::panic::PanicInfo) -> ! {
    // SAFETY: `abort` never returns, so this handler cannot unwind
    // across the C ABI and no Rust cleanup runs after the call.
    unsafe { abort() }
}

/// Counts bytes by writing `len` through `out` on success.
///
/// Returns 0 and writes the count, or returns 1 without writing when
/// `out` is null or `data` is null with a nonzero `len`.
///
/// # Safety
///
/// The caller must guarantee, for the duration of this call only:
///
/// - If `out` is non-null, it is 8-byte aligned, writable for one
///   `u64`, disjoint from `[data, data + len)`, and not aliased by
///   any other mutable borrow.
/// - Non-null `data` at positive length covers `len` readable bytes.
///   Null arguments are checked inputs, including the status-1 cases.
///
/// `data` is never dereferenced, sliced, or retained, and `*out` is
/// never read. Violating these requirements is a caller error
/// outside this ABI, not a status-1 case.
#[cfg_attr(not(ni01_v2_only), export_name = "yom_bytecount_v1_count")]
#[cfg_attr(ni01_v2_only, export_name = "yom_bytecount_v2_count")]
pub unsafe extern "C" fn yom_bytecount_v1_count(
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

    // SAFETY: `out` is non-null here (checked above) and the caller
    // guarantees the alignment, writability, disjointness, aliasing,
    // and call-duration requirements documented under `# Safety`.
    // This is the only write through `out`; `*out` is never read and
    // `data` is never dereferenced or retained.
    unsafe {
        out.write(len);
    }
    0
}
