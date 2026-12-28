# `std.log` — diagnostic messages

```yom
import std.log

fn report() -> Result[int, InputError]:
    return log.warn("No records found")
```

`info(message: string)`, `warn(message: string)` and `error(message: string)`
write `INFO: `, `WARN: ` or `ERROR: ` followed by the message and LF to
stderr. They flush before returning `Result[int, InputError]`: the UTF-8
byte count including prefix and LF, or `Err(InputError.Io)` for a stream
failure. A partial write can already have reached the stream. Messages
are literal text, including embedded newlines. Stdout is independent.
