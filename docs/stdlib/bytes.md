# `std.bytes` — owned byte buffers

```yom
import std.bytes

fn main():
    let data = bytes.encode_utf8("café")
    print(bytes.count(data, 97))
    match bytes.decode_utf8(data):
        case Option.Some(text):
            print(text)
        case Option.None:
            print("Invalid text")
```

`encode_utf8(text: string) -> buffer` copies the UTF-8 bytes.
`decode_utf8(data: buffer) -> Option[string]` returns independently
owned validated text, including `Some("")` for an empty buffer. Invalid,
truncated or overlong encodings and surrogates return `None`.
Embedded NUL round-trips: `"a\0b"` encodes as bytes 97, 0, 98.
Neither operation consumes the input.

- `get_or(data, index: int, fallback: u8) -> u8` uses the fallback for
  any negative or out-of-range index.
- `find(data, value: u8) -> Option[int]` returns the first byte index.
- `count(data, value: u8) -> int` counts occurrences.
- `slice(data, start: int, end: int) -> buffer` copies `[start, end)`.
  The caller must ensure `0 <= start <= end <= buffer_len(data)`.
  Invalid bounds trap at the bundled helper's own source location.
  A byte slice can split a UTF-8 character.
- `concat(left: buffer, right: buffer) -> buffer` copies both inputs.

## Fixed-width integers

Before, reading a binary header meant checking each range and combining
individual `buffer_get` results by hand. Now the function name gives the
width, signedness and byte order. For example, the first four bytes in
`"ABCD"` are `41 42 43 44` in hexadecimal:

```yom
import std.bytes

fn main():
    let data = bytes.encode_utf8("ABCD")
    match bytes.read_u32_be(data, 0):
        case Result.Ok(number):
            print(number)
        case Result.Err(error):
            print("Incomplete header")
```

For each of `i16`, `u16`, `i32`, `u32`, `i64`, `u64`, replace `T` below
with the exact type and `order` with `le` (least significant byte first)
or `be` (most significant byte first):

- `read_T_order(data: buffer, offset: int) -> Result[T, ByteError]`
- `write_T_order(mut data: buffer, offset: int, value: T) -> Result[void, ByteError]`

Offsets are zero-based byte positions and need not be aligned. Signed values
use two's complement. The bytes `78 56 34 12` read as `305419896` with
`read_u32_le` or `2018915346` with `read_u32_be`. Writes replace existing
bytes, never extend the buffer, and require the exact integer type. Use
`std.convert` for explicit conversions. See the runnable
[dimensions example](../../examples/binary_dimensions.yom).

## Growing and moving bytes

These functions return `Result[void, bytes.ByteError]` and require `mut`
at the call site. Success is `Result.Ok()`.

- `reserve(mut data: buffer, additional: int)` makes space for `additional`
  bytes beyond the current length. It does not initialize or expose new bytes.
- `append(mut data: buffer, source: buffer)` copies all bytes from a distinct
  buffer. The caller keeps both buffers.
- `copy_within(mut data: buffer, source: int, destination: int, count: int)`
  copies `count` bytes as if from a snapshot. For example, copying three bytes
  from 0 to 1 changes `00 01 02 03` to `00 00 01 02`.

Match `bytes.ByteError.Bounds` for a negative amount or invalid range,
including a truncated integer. A zero-length range may start at the end.
`bytes.ByteError.Overflow` means the requested growth cannot be represented.
On either error the destination length and bytes are unchanged. Actual
allocation exhaustion remains fatal, not an `Overflow` result.
