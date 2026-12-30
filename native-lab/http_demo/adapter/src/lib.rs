//! Yom native adapter for the Rust `ureq` HTTP client.
//!
//! This crate is an independent native library: it depends on the existing
//! `ureq` crate, adds no Yom compiler intrinsics, and exports one C ABI
//! function matching the reviewed `borrowed_bytes_to_int_v1` profile.
//!
//! The exported function performs one HTTP GET for the UTF-8 URL in the
//! borrowed Yom string and writes the numeric HTTP status to `out`. Transport
//! or protocol failures map to provider status 3; invalid text maps to 1.

use std::slice;
use std::time::Duration;

const INVALID_ARGUMENT: i32 = 1;
const PROVIDER_ERROR: i32 = 3;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Performs an HTTP GET and returns the status code through `out`.
///
/// # Safety
///
/// `out` must be non-null, 8-byte aligned, writable for one `u64`, and valid
/// only for this call. `data` must be null only when `len == 0`; otherwise it
/// must cover `len` readable bytes for this call. The adapter never retains
/// either pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn yom_http_status_v1_count(
    data: *const u8,
    len: u64,
    out: *mut u64,
) -> i32 {
    if out.is_null() || (data.is_null() && len != 0) {
        return INVALID_ARGUMENT;
    }

    let bytes = if len == 0 {
        &[]
    } else {
        // SAFETY: the caller provides len readable bytes for this call and
        // the slice is not retained after the call.
        unsafe { slice::from_raw_parts(data, len as usize) }
    };

    let Ok(url) = std::str::from_utf8(bytes) else {
        return INVALID_ARGUMENT;
    };
    if url.is_empty() {
        return INVALID_ARGUMENT;
    }

    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build();
    let agent: ureq::Agent = config.into();
    let response = match agent.get(url).call() {
        Ok(response) => response,
        Err(_) => return PROVIDER_ERROR,
    };
    let status = u64::from(response.status().as_u16());
    // SAFETY: out is non-null, aligned and private caller/ABI storage; this
    // is the sole write and it happens only after the request succeeds.
    unsafe { out.write(status) };
    0
}
