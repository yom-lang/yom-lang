# `std.collections` — ordered sets of bytes

```yom
import std.bytes
import std.collections

fn main():
    let ids = bytes.encode_utf8("aba")
    let distinct = collections.unique(ids)
    print(buffer_len(distinct))
```

Prints `2`. The storage is Yom's `buffer`. `contains(data, key: u8)`
returns a boolean. `unique(data)`, `union(left, right)`,
`intersection(left, right)` and `difference(left, right)` each return
a fresh buffer without duplicates. Ordering follows first occurrence in
the left input, then the right for union. Difference means left minus right.
Inputs remain reusable. These linear membership scans target small sets;
the elements are bytes, not characters, strings or arbitrary records.
Owned generic `List[T]`, `Map[K, V]` and `Set[T]` are compiler-known
language collections documented in [ADR-040](../ADR-040.md), not functions
of this module.
