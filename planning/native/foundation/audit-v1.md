# F01-01 frozen interface · schema 1

Baseline `62c56ffe386eadf24e3d10a8021572a24d4055dc`. Transcribe these
vectors independently of runner execution. Never update from candidate output.
Strings below use JSON escapes, UTF-8, LF, no BOM. Substitute braces only
for named parameters. Each CLI case gets fresh sibling `app` and `lib`,
each containing `main.yom` and `yom.toml`. Manifest for P = directory name:

```text
schema_version = 1
[package]
name = "{P}"
version = "0.1.0"
entry = "main.yom"
```

Include final LF and append `[dependencies]\nlib = { path = "../lib" }\n`
only for app. Default lib is `pub fn ok() -> int:\n    return 1\n`.
Diagnostic notation: ordered error code and half-open byte offsets in app/main.yom
unless marked lib/main.yom. Every related list empty. `pass` means zero
diagnostics and exit 0; any listed errors require exit 1. No other diagnostics.

## Source vectors in execution order

`fn conv(x: {A}) -> {B}:\n    return x\n\nfn main():\n    print(0)\n`

```text
id             A      B     error
u8-int         u8     int   E2005 34:35
i64-int        i64    int   E2005 35:36
float-f64      float  f64   E2005 37:38
int-u8         int    u8    E2005 34:35
```

For each row run local first. D = `pub fn get() -> {T}:\n    return {V}\n`
prefixed for Size rows with `pub struct Size:\n    width: int\n\n`.
M = `fn main():\n    let x = lib.get()\n` followed for Result rows by
`    discard_result(x)\n`. Imported app = `import lib\n\n` + M, lib = D.
Local app = D with all `pub ` removed + `\n` + M without `lib.`; default lib.
All locals pass. Errors below point at `get` in lib/main.yom.

```text
local ID       import ID       T                    V                               imported
local-buffer   import-buffer   Result[buffer, int]  Result.Ok(buffer_new())         pass
local-bool     import-bool     Result[bool, int]    Result.Ok(true)                 E2024 7:10
local-option   import-option   Option[buffer]       Option.Some(buffer_new())       E2024 7:10
local-void     import-void     Result[void, int]    Result.Ok()                     E2024 7:10
local-string   import-string   Result[int, string]  Result.Err("oops")              E2024 7:10
local-size     import-size     Size                 Size { width: 2 }               E2024 40:43
local-result   import-result   Result[Size, int]    Result.Ok(Size { width: 2 })    E2024 40:43
```

Next two apps are complete. For the last seven append
`\nfn main():\n    print(1)\n` and use lib `pub struct Size:\n    width: int\n`.

```json
[
 ["keyword","import lib\n\nfn main():\n    print(lib.requires(1))\n","E1101 37:45"],
 ["binary","import std.fs\n\nfn main():\n    let x = fs.read_bytes(\"a\")\n    discard_result(x)\n","E2024 41:51"],
 ["resource","resource Token:\n    id: int\n    fn close(mut self):\n        print(self.id)\n\nfn open() -> Result[Token, int]:\n    return Result.Ok(Token { id: 1 })\n","E2026 96:101"],
 ["contract","fn count(b: buffer) -> int:\n    ensures result == buffer_len(b)\n    return buffer_len(b)\n","E2013 50:63"],
 ["image","struct Image:\n    width: int\n    pixels: buffer\n\nfn sample() -> Result[Image, int]:\n    return Result.Ok(Image { width: 1, pixels: buffer_new() })\n","pass"],
 ["error","enum Error:\n    Missing\n\nfn sample() -> Result[void, Error]:\n    return Result.Err(Error.Missing)\n","pass"],
 ["list","fn count(items: List[string]) -> int:\n    return 0\n","E2006 16:28"],
 ["qualified","import lib\n\nfn use_size(s: lib.Size) -> int:\n    return s.width\n","E1101 30:31; E1101 30:31; E1101 31:35"],
 ["generic","pub fn identity[T](x: T) -> T:\n    return x\n","E2032 16:17"]
]
```

`sdk-requires`, `sdk-test`, `sdk-import`, `sdk-ok`: N = literal suffix after
`sdk-`. Each **accepts** on the historical branch. Pass compact sorted JSON
to `native-lab/sdk/yni/generate.py` function `validate` in a fresh Python
child via `runpy.run_path`; normal return exit 0, no diagnostics or stderr.

```json
{"abi_major":1,"exports":{"{N}":{"profile":["int"],"symbol":"yni_lib_v1_{N}"}},"ownership":"read_call_only","package":"lib","panic":"abort","schema":2}
```

## Runner contract

`python native-lab/foundation/check.py --all` or `--order F01` only.
Resolve absolute repo `target/debug/yom[.exe]` before changing cwd to app.
Run `check main.yom` and diagnostic side channel `check main.yom --json`
with the same exit. All plain CLI and SDK stdout hex `""`. Plain stderr
empty on success; on rejection require corresponding error headers and
no panic/internal failure. JSON mode stderr empty; decode stdout as one
schema_version 1 document and compare ordered diagnostics as above including
severity, never treat diagnostic transport as program output. Timeout 15 s
per child. Reject invalid/missing inputs and duplicate IDs/keys before use.

Each case file is `{"version":1,"cases":{ID:value}}` with exact inventory.
Sources value `{app,lib}` (source strings) or `{description}` (SDK JSON string);
metadata `{index,backend}` zero-based above, `check` or `sdk`. Both oracle
files `{expected_exit,stdout_hex,diagnostics}` initially identical.
Each diagnostic `{code,severity,file,start,end,related}`. Canonical files
and report: compact sorted keys, UTF-8, one trailing LF. Report stdout
`{"version":1,"cases":[...]}` in execution order with oracle fields,
`id`, `host` (Linux GNU or Windows MSVC x86_64 target triple), `backend`,
`input` (source value), `limits:{"seconds":15}`, `events`, `live_delta`,
`artifacts` each `{"na":"validation only"}`. Normalize only known file paths
to sibling-relative names. Emit success report only after all comparisons;
failure diagnostic on stderr, nonzero exit. No automatic promotions.
