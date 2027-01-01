#!/usr/bin/env python3
"""Generate NI-02 C and Rust bindings from one strict binding description.

Usage: python generate.py DESCRIPTION OUTPUT_DIR

The description is validated completely into a single model before
anything is written. Valid descriptions produce deterministic UTF-8
``binding.h`` and ``binding.rs`` files (LF line endings, independent of
input key order and of all paths). Invalid descriptions fail with a
field-specific diagnostic and leave any existing output pair unchanged.
"""

import json
import re
import sys
from pathlib import Path


class DescriptionError(Exception):
    """A field-specific description diagnostic."""

    def __init__(self, field, message):
        super().__init__(message)
        self.field = field
        self.message = message


class DuplicateKey(Exception):
    def __init__(self, key):
        super().__init__(key)
        self.key = key


def fail(field, message):
    raise DescriptionError(field, message)


def strict_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise DuplicateKey(key)
        result[key] = value
    return result


def reject_constant(value):
    raise ValueError("invalid JSON constant " + value)


def load_description(path):
    try:
        text = path.read_bytes().decode("utf-8")
    except OSError as exc:
        fail("description", "cannot read file (%s)" % (exc.strerror or exc))
    except UnicodeDecodeError:
        fail("<root>", "expected UTF-8 JSON")
    try:
        return json.loads(
            text, object_pairs_hook=strict_object, parse_constant=reject_constant
        )
    except DuplicateKey as exc:
        fail(exc.key, "duplicate key")
    except json.JSONDecodeError as exc:
        fail("<root>", "invalid JSON (%s)" % exc.msg)
    except (ValueError, RecursionError):
        fail("<root>", "invalid JSON value or nesting")


def exact_keys(value, required, prefix):
    if type(value) is not dict:
        fail(prefix[:-1] if prefix else "<root>", "expected object")
    for key in required:
        if key not in value:
            fail(prefix + key, "missing required field")
    for key in sorted(value):
        if key not in required:
            fail(prefix + key, "unexpected field")


def expect_int(value, field, expected):
    # type() rather than isinstance() keeps booleans and floats such as
    # 1.0 from passing as integer literals.
    if type(value) is not int or value != expected:
        fail(field, "expected integer %d" % expected)


def expect_string(value, field, expected):
    if type(value) is not str or value != expected:
        fail(field, 'expected "%s"' % expected)


def expect_identifier(value, field):
    if type(value) is not str or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", value):
        fail(field, "expected nonempty string identifier")


def validate_output(output):
    if type(output) is not dict:
        fail("output", "expected object")
    if "ownership" not in output:
        fail("output.ownership", "missing required field")
    ownership = output["ownership"]
    if type(ownership) is not str:
        fail("output.ownership", "expected string")
    if ownership == "owned":
        # Allocator and release are checked, in that order, before the
        # unsupported ownership itself is rejected.
        for key in ("allocator", "release"):
            field = "output." + key
            if key not in output:
                fail(field, "missing required field")
            expect_identifier(output[key], field)
        fail("output.ownership", 'unsupported ownership "owned"')
    if ownership != "caller":
        fail("output.ownership", 'expected "caller"')
    if "allocator" in output:
        fail("output.allocator", "unexpected field")
    if "release" in output:
        fail("output.release", "unexpected field")
    exact_keys(output, ("layout", "ownership", "write_on"), "output.")
    expect_string(output["layout"], "output.layout", "u64")
    expect_string(output["write_on"], "output.write_on", "success")


def validate_description(data):
    """Validate the exhaustive schema and return the normalized model."""
    exact_keys(
        data,
        ("schema", "abi_major", "convention", "panic", "symbol",
         "input", "output", "status"),
        "",
    )
    expect_int(data["schema"], "schema", 1)
    expect_int(data["abi_major"], "abi_major", 1)
    expect_string(data["convention"], "convention", "C")
    expect_string(data["panic"], "panic", "abort")
    symbol = data["symbol"]
    if type(symbol) is not str or not re.fullmatch(
        r"yom_[a-z][a-z0-9_]*_v1_count", symbol
    ):
        fail("symbol", "expected string matching yom_[a-z][a-z0-9_]*_v1_count")

    exact_keys(data["input"], ("layout", "ownership", "duration", "retain"),
               "input.")
    expect_string(data["input"]["layout"], "input.layout", "bytes_u64")
    expect_string(data["input"]["ownership"], "input.ownership", "borrow")
    expect_string(data["input"]["duration"], "input.duration", "call")
    if type(data["input"]["retain"]) is not bool or data["input"]["retain"] is not False:
        fail("input.retain", "expected false")

    validate_output(data["output"])

    exact_keys(data["status"], ("ok", "invalid_argument"), "status.")
    expect_int(data["status"]["ok"], "status.ok", 0)
    expect_int(data["status"]["invalid_argument"], "status.invalid_argument", 1)
    return symbol


C_TEMPLATE = """/*
 * Generated NI-02 checked C binding. Do not edit by hand.
 *
 * The raw declaration below does not by itself establish that a linked
 * provider is correct or trustworthy; link only an audited provider that
 * honours the NI-01 pointer and status contract.
 */
#ifndef @GUARD@
#define @GUARD@

#include <stddef.h>
#include <stdint.h>

/*
 * Raw provider entry point (plain target C convention).
 *
 * Null output or null data with positive len returns 1 without writing.
 * Non-null data covers len readable bytes. A non-null output must be
 * 8-byte aligned, writable for one uint64_t and disjoint from the input.
 * Neither pointer is retained. The provider never reads data or *out.
 */
int32_t @SYMBOL@(const uint8_t *data, uint64_t len, uint64_t *out);

/*
 * Checked wrapper. Returns 0 on success (only then is *out written),
 * 1 for a null destination, a null nonempty input, or a provider
 * invalid-argument status, 2 for a length or count outside int64_t,
 * and 3 for any other nonzero provider status.
 */
static inline int32_t binding_count(const uint8_t *data, uint64_t len, int64_t *out)
{
    uint64_t raw_count = 0;
    int32_t status;

    if (out == NULL) {
        return 1;
    }
    if (data == NULL && len != 0) {
        return 1;
    }
    if (len > (uint64_t)INT64_MAX) {
        return 2;
    }

    status = @SYMBOL@(data, len, &raw_count);
    if (status == 1) {
        return 1;
    }
    if (status != 0) {
        return 3;
    }
    if (raw_count > (uint64_t)INT64_MAX) {
        return 2;
    }
    *out = (int64_t)raw_count;
    return 0;
}

#endif /* @GUARD@ */
"""

RUST_TEMPLATE = """//! Generated NI-02 checked Rust binding. Do not edit by hand.
//!
//! This module declares the raw provider entry point and a checked
//! wrapper over it. The declaration alone cannot establish that the
//! linked provider honours the contract documented on `binding_count`;
//! link only an audited provider implementation.

extern "C" {
    /// # Safety
    /// Link only the audited provider described below. Non-null data
    /// covers len readable bytes. Non-null out must be 8-byte aligned,
    /// writable for one u64 and disjoint from input during the call.
    /// Null out or null data with positive len returns 1 without writing.
    pub fn @SYMBOL@(data: *const u8, len: u64, out: *mut u64) -> i32;
}

/// Errors returned by the checked [`binding_count`] wrapper.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The provider rejected the argument (status 1).
    InvalidArgument,
    /// The input length or returned count is outside `i64` range.
    Range,
    /// The provider returned an unexpected nonzero status.
    Provider,
}

/// Counts the bytes in `input` by calling the raw provider once.
///
/// The input length is rejected before dispatch when it exceeds
/// `i64::MAX`. The provider status is inspected before the returned
/// count is read, and counts above `i64::MAX` are rejected before
/// conversion. No allocation is performed and the slice is borrowed
/// only for the duration of the call.
///
/// # Safety
///
/// This function is `unsafe` because a generated declaration cannot
/// prove that the linked provider is correct. The caller must ensure
/// that the provider exported as `@SYMBOL@` is an audited
/// implementation that:
///
/// - honours the exact C signature and the status mapping used here
///   (0 success, 1 invalid argument, any other nonzero failure);
/// - borrows `data` only for the call, never dereferences it or
///   constructs a slice from it, and retains neither
///   pointer after returning;
/// - writes exactly one `u64` through `out` on success only, never
///   reads `*out`, and never writes outside `out`;
/// - never panics or unwinds across the ABI, performs no callbacks,
///   and imposes no requirement this wrapper cannot satisfy for
///   the aligned, disjoint private count storage it passes.
///
/// The wrapper itself passes an aligned, disjoint private `u64`
/// initialized to zero, so no raw output storage is exposed.
pub unsafe fn binding_count(input: &[u8]) -> Result<i64, Error> {
    if input.len() > i64::MAX as usize {
        return Err(Error::Range);
    }

    let mut raw_count: u64 = 0;
    // SAFETY: the slice pointer and length are valid for this call
    // and are not retained; `raw_count` is an aligned, initialized,
    // disjoint private `u64`. Provider behaviour (borrow duration,
    // write-on-success only, status mapping, no unwinding) is the
    // caller-guaranteed contract documented above.
    let status = unsafe {
        @SYMBOL@(input.as_ptr(), input.len() as u64, &mut raw_count)
    };
    if status == 1 {
        return Err(Error::InvalidArgument);
    }
    if status != 0 {
        return Err(Error::Provider);
    }
    if raw_count > i64::MAX as u64 {
        return Err(Error::Range);
    }
    Ok(raw_count as i64)
}
"""


def render(template, symbol):
    text = template.replace("@GUARD@", symbol.upper() + "_BINDING_H")
    text = text.replace("@SYMBOL@", symbol)
    return text.replace("\r\n", "\n").replace("\r", "\n").encode("utf-8")


def main(argv):
    if len(argv) != 3:
        print("usage: python generate.py DESCRIPTION OUTPUT_DIR", file=sys.stderr)
        return 2
    try:
        symbol = validate_description(load_description(Path(argv[1])))
        files = {
            "binding.h": render(C_TEMPLATE, symbol),
            "binding.rs": render(RUST_TEMPLATE, symbol),
        }
    except DescriptionError as exc:
        print("error: %s: %s" % (exc.field, exc.message), file=sys.stderr)
        return 1
    output_dir = Path(argv[2])
    try:
        output_dir.mkdir(parents=True, exist_ok=True)
        for name, contents in files.items():
            (output_dir / name).write_bytes(contents)
    except OSError as exc:
        print("error: output: cannot write generated files (%s)"
              % (exc.strerror or exc), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
