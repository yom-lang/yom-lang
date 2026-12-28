# `std.sort` — unsigned byte ordering

```yom
import std.bytes
import std.sort

fn main():
    let ordered = sort.sorted(bytes.encode_utf8("caba"))
    print(sort.lower_bound(ordered, 98))
```

Prints `2`. `sorted(data: buffer) -> buffer` returns an independent
ascending stable merge sort, including for empty or already sorted inputs.
`is_sorted(data: buffer) -> bool` checks nondecreasing order.

Use `lower_bound(data, key: u8) -> int` on ascending data to find the
first insertion point, possibly `buffer_len(data)`. `binary_search(data,
key: u8) -> Option[int]` returns the first matching index or None.
Both searches use logarithmic comparisons and assume sorted input.
This orders raw bytes, not Unicode text or arbitrary application records.
