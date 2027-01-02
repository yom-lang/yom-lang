# std.fs — bounded binary and UTF-8 text files

`std.fs` provides UTF-8 text and [binary file operations](../ADR-046.md#files) backed by
native host I/O on Windows and Linux ([ADR-029](../ADR-029.md#production-host-operations)):

```yom
import std.fs

fn main():
    match fs.write_text("settings.txt", "12"):
        case Result.Ok():
            print("saved")
        case Result.Err(error):
            print("write failed")
    match fs.read_text("settings.txt"):
        case Result.Ok(text):
            print(text)
        case Result.Err(error):
            print("read failed")
```

`fs.read_text(path)` returns `Result[string, FileError]`. It reads at most
8 MiB (8,388,608 bytes); limit plus one probe byte is `TooLarge` before
decoding. Valid UTF-8 is returned as an owned string with its BOM and
line endings preserved. Malformed UTF-8 is `InvalidText`. File contents
preserve embedded NUL on both read and write.

`fs.write_text(path, text)` returns `Result[void, FileError]`. An existing
file is truncated before writing; a failure can leave a partial file, and
no atomicity or durability is promised. Flush means hand-off to the OS.
Write success is matched as `Result.Ok()`.

Paths are converted once at the host boundary: wide strings on Windows and
UTF-8 bytes on Linux. Resolve relative paths against the running program's
working directory, not its `yom.toml` manifest. Empty or NUL-containing paths,
directories, and invalid path syntax are `InvalidPath`; a missing file or
parent is `NotFound`; access denial is `PermissionDenied`; other host failures
are `Io`. The platform decides case and path syntax. No path normalization or
directory creation is performed. `std.path` remains lexical and optional.

`std.fs` has no effects during `yom check` or editor analysis. Host failures
are values, not traps; normal ownership and `Result` handling apply.

## Binary files

Before, `fs.read_text(path)` rejected malformed UTF-8, and encoding the
returned text could not recover the rejected bytes. Use `read_bytes` to
preserve arbitrary file contents, including zero and `ff` bytes:

```yom
import std.fs

fn copy_file(source: string, destination: string) -> Result[void, FileError]:
    let data = fs.read_bytes(source)?
    return fs.write_bytes(destination, data)
```

- `read_bytes(path: string) -> Result[buffer, FileError]` returns a new
  owned buffer. The default limit is 8 MiB (8,388,608 bytes).
- `read_bytes_with_limit(path: string, max_bytes: int) -> Result[buffer, FileError]`
  replaces that limit, including when it is larger. A negative limit gives
  `FileError.TooLarge` before even checking the path. Zero accepts only an
  empty file. Exact fits succeed; one extra byte gives `TooLarge`, never a
  partial buffer.
- `write_bytes(path: string, data: buffer) -> Result[void, FileError]` borrows
  both arguments and creates or truncates the file. Success is `Result.Ok()`.
  A failed write may leave a partial file. Flushing does not make the write
  atomic or guarantee durability.

Paths and host errors follow the text rules above. Only the payload skips
text validation. The [dimensions example](../../examples/binary_dimensions.yom)
writes a file in the working directory, reads it back and prints `640` and
`480` on separate lines.
