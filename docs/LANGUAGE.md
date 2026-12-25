# Language

## Source and execution
UTF-8 files use `.yom`; four spaces per indentation level, no tabs. Newline terminates statements except inside delimiters. `#` starts a comment. Identifiers initially ASCII letters, digits and underscore, not starting with a digit. Modules have explicit imports; no implicit global initialization with side effects. Entry point `fn main()` or `async fn main()`; return void or int exit status (0–255 on Linux). Evaluation order left to right; short circuit `and`, `or`. Integer overflow traps in all build modes unless explicit wrapping operation. Division by zero and invalid indexing trap. No implicit numeric narrowing or truthiness.

```yom
fn add(a: int, b: int) -> int:
    return a + b

fn main():
    let name = "Yom"
    var count = 0
    while count < 3:
        print(name)
        count += 1

test "addition":
    assert add(2, 3) == 5
```
`let` immutable, `var` mutable. Bare local assignment requires existing mutable binding. Shadowing in same scope forbidden. Functions require parameter and return annotations (omitted return means void). Blocks introduce scopes. `if/else`, `while`, `for x in iterable`, `break`, `continue`, `return`, `match` supported by phases. Match on closed enums must be exhaustive. Struct construction uses named fields; defaults evaluated per construction. No implicit null; Option and Result are tagged enums. `?` unwraps Ok or returns Err of compatible type; cleanup runs. `with` binds a uniquely owned resource and guarantees scope cleanup. `unsafe` marks operations requiring programmer proof, not disabling type checking. `parallel` is defined in CONCURRENCY. Public exports use `pub`. No implicit exceptions; panic aborts in initial releases. User-visible strings use UTF-8; indexing by byte is explicit, iteration yields Unicode scalar values. Interpolation, closures, generics and async are staged, not foundation features.

Native requires, ensures, invariant and assert follow CONTRACTS.md; contract violations follow the abort-only initial panic policy.
