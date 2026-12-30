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
