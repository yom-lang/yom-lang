# `std.path` — lexical path operations

```yom
import std.path

fn main():
    print(path.join_posix("/work", "a.txt"))
    print(path.filename_windows("C:\\work\\a.txt"))
```

Prints `/work/a.txt` and `a.txt` on either host. Choose the grammar
explicitly. Both inputs and outputs are strings except the boolean tests.

- `is_absolute_posix(text)` checks the leading `/`.
- `is_absolute_windows(text)` accepts a rooted drive or ordinary UNC
  server/share path, with either slash. `C:foo` and `\foo` are not absolute.
- `filename_posix(text)` and `filename_windows(text)` return the last
  component, empty after a trailing separator. Windows strips a drive prefix.
- `join_posix(base, child)` and `join_windows(base, child)` append a
  relative component with a separator when needed. Empty child preserves
  the base. Absolute child replaces the base. On Windows a drive-qualified
  child replaces the base, a rooted child retains a base drive letter,
  and joining `C:` to `foo` yields `C:foo`.

These functions do not access the filesystem, resolve `..`, validate
filenames or implement Windows device namespaces.
