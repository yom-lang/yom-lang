# P4.03 specialization observations

First parameter-return subset, rbuild `20261229T220247Z-b39a9f88290c`,
Linux `1.100.1-x86_64-unknown-linux-gnu` (toolchain report
`20261229T220926Z-ad68d0a57bef`), release profile, same builder and test process.

```powershell
rbuild cargo test --locked --release -p yom-driver --test generics -- --include-ignored --nocapture --test-threads=1
```

| Workload | Instances | Median pass (ns) | Executable bytes | Delta (bytes) |
| --- | ---: | ---: | ---: | ---: |
| Concrete `id(int)` | 0 | 60 | 68,984 | 0 |
| Generic `id(1)` | 1 | 660 | 68,992 | +8 |
| Four nested `int` calls | 1 | 540 | 73,088 | +4,104 |
| `int`, `u8`, `i32`, `u16` | 4 | 1,460 | 73,312 | +4,328 |

Each workload printed `1` under the interpreter and native execution.
After a warmup, five calls to `monomorphize` were timed on fresh copies of
the same single-module HIR. Timing excludes cloning the input, type checking,
instance reservation, MIR lowering and code generation. Size is the whole
linked executable; the last two programs also change the caller. Neither
size nor timing is a threshold. The repeated workload asserts one instance.

Conditional bodies, `20261229T234151Z-b0084fa784e8`: medians in table order
were 60, 760, 600 and 1,770 ns. Repeat `20261229T234928Z-df8f98e95d28`:
60, 700, 750 and 1,870 ns. Instance counts, sizes and deltas matched the
table. Neither run selected the terminating recursion fixture.

Recursive calls and concrete locals, `20261229T235820Z-d016b351f7b5`:
all 11 release driver tests passed, including terminating mutual recursion.

| Workload | Instances | Median pass (ns) | Executable bytes | Delta (bytes) |
| --- | ---: | ---: | ---: | ---: |
| Concrete `id(int)` | 0 | 60 | 68,984 | 0 |
| Generic `id(1)` | 1 | 770 | 68,992 | +8 |
| Four nested `int` calls | 1 | 720 | 73,088 | +4,104 |
| `int`, `u8`, `i32`, `u16` | 4 | 2,210 | 73,312 | +4,328 |
