# Mapping worksheet

Copy this section into the package proposal. Fill every field or explain why
it does not apply. Cite the upstream version's actual declarations; a name
or a successful link does not establish a function's type.

```text
Package/version and user operation:
Yom import, call, signature and example success/error:
Upstream repository, release URL, revision, checksum and verification:
Maintenance status, alternatives and reason for this binding:
License(s), changes, redistributable files and notices per host:
Provider revision, lockfile/digest, features, toolchain and flags:
Export -> exact upstream declaration(s), source links and prerequisites:
Schema, ABI major, symbol, ordered profile, result and byte limit/rationale:
Each input: units, encoding, NUL policy, range before conversion, aliasing:
Output: owner, initialization, empty value, overflow detection:
Resources: acquire -> release on success, early failure and cleanup failure:
External effects, time bound, call count, redirects/retries, thread assumptions:
Upstream return/exception -> exact Yom Result for every case:
Contract obligations, pure predicates and checks retained:
Independent oracle, boundary fixtures and expected outcomes:
Open questions, reviewer, verdict and reviewed revision:
```

## Select a declaration

Start with [measurements.json](../../../native-lab/sdk/yni/fixtures/measurements.json)
or [zlib.json](../../../native-lab/zlib/zlib.json). Use `abi_major: 1`,
`ownership: "read_call_only"` and `panic: "abort"`. Choose lowercase ASCII
names starting with a letter, then letters, digits or underscores. Avoid
keywords, reserved names, macros and collisions across the entire link graph.

| Schema | Ordered arguments (1–4) | Export fields | Yom return |
|---|---|---|---|
| 2 | `int`, `string` | `symbol: yni_<package>_v1_<export>`, `profile` | `Result[int, int]` |
| 3 | `int`, `string`, `buffer` | `symbol: yni3_<package>_v1_<export>`, `profile`, `result` (`string` or `buffer`), `capacity` (integer 1–16777216 bytes) | `Result[string, int]` or `Result[buffer, int]` |

`profile` is an array, not a set. Schema 1's unsigned count and error mapping
are legacy semantics; never infer them from a one-string profile.

| Value | C provider | Safe Rust provider |
|---|---|---|
| `int` | `int64_t` | `i64` |
| `string` | `const uint8_t *, uint64_t` in UTF-8 bytes | `&str` |
| `buffer` | `const uint8_t *, uint64_t` arbitrary bytes | `&[u8]` |
| Schema 2 tail | `int64_t *out` | no extra argument; return `Result<i64, i32>` |
| Schema 3 tail | `uint8_t *dst, uint64_t capacity, uint64_t *written` | `&mut [u8]`; return `Result<usize, i32>` |

C returns `int32_t` status. Zero means success; initialize the scalar or
the entire reported prefix and its exact byte count (zero for empty).
There is no terminator allowance. Use 1 for invalid input, 2 for range or
capacity, 3 for provider/protocol failure. Yom maps other nonzero statuses
to 3; Rust `Err(0)` is also failure. Never interpret a failed output.

Each nonempty slice must fit one live allocation. Read-only inputs may
overlap. Never mutate, free or retain them. Never use `strlen` on counted
text: NUL is valid. Reject embedded NUL before a NUL-terminated API and
make a terminated copy if needed. Check narrowing before access. Caller
outputs are aligned, writable, exclusive and disjoint from each other and
inputs. No pointer escapes or unwinding. Release provider resources before
returning. The caller owns initialized scratch and the separate length slot
(initially `UINT64_MAX`). On failure leave the caller's slot untouched.
The adapter checks length and text validity; the runtime independently
validates and copies success into a fresh owner. Never retry the operation
to size a result or truncate it. A bounded extra read on the same stream
can distinguish an exact fit from overflow.

## Worked mappings

**C:** [zlib 1.4 provider](../../../native-lab/zlib/provider.c).
`zlib.compress(buffer)` uses `compress2` at the default level.
`zlib.decompress(buffer)` uses `inflateInit`, `inflate` and `inflateEnd`.
Both return `Result[buffer, int]` with a 65,536-byte output bound. Guard
`UINT32_MAX` before narrowing. Require one complete checked stream; an empty
payload succeeds, a missing stream, dictionary or trailing data gives 1.
An observed extra output byte gives 2, cleanup failure gives 3. The
[header](../../../native-lab/zlib/provider.h) scopes name mapping to the
adapter so the real library's `compress` remains intact. See the
[source pin and notice](../../../native-lab/zlib/README.md).

**Rust:** [ureq 3.6.1 provider](../../../native-lab/http_body/src/provider.rs)
with [locked dependencies](../../../native-lab/http_body/Cargo.lock), default
features off. [http.json](../../../native-lab/http_body/http.json) maps
`http.get(string)` to text and `http.get_bytes(string)` to bytes. Both use
a fresh agent, one plain HTTP GET, five-second global timeout, no proxy,
redirect or retry. Unsupported URLs including HTTPS give 1 before I/O;
more than 65,536 bytes gives 2; non-2xx, timeout, incomplete response or
invalid UTF-8 for text gives 3. Binary output preserves invalid text bytes.
Review [licensing and scope](../../../native-lab/http_body/README.md).

**Contracts:** match the native `Result` first. In [zlib.yom](examples/zlib.yom)
the ordinary helper `remaining` checks the decoded byte count using only
integer predicates. Never put foreign calls or effects in a predicate or
replace recoverable input errors with contract aborts. Preserve unproven
checks; tests do not prove a [contract](../../../docs/CONTRACTS.md).
