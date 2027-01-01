# std.fs — bounded UTF-8 text files

This preview exposes two text-file operations backed by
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
