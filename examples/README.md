# Learn Yom by running it

Use the current development `yom` from the repository root. Start with
`yom run examples/hello.yom`, then `yom test examples/hello.yom`. You should
see `Yom` three times and one passing addition test. Replace `run` with
`check` to check a program without running it.

## Small programs

| Source | Command | What to look for |
|---|---|---|
| [Hello](hello.yom) | `yom run examples/hello.yom` | A half-open range visits 0, 1 and 2. |
| [Integer conversions](integer_conversions.yom) | `yom run examples/integer_conversions.yom` | `255` twice; `yom test examples/integer_conversions.yom` checks that 256 fails rather than wrapping. |
| [Exact float conversions](float_conversions.yom) | `yom run examples/float_conversions.yom` | `Precision loss`: 16777217 cannot be represented exactly as `f32`. |
| [Contract lengths](contract_lengths.yom) | `yom run examples/contract_lengths.yom` | `0`, `2`, `3`, `3`, `3`, `3` on separate lines. Lengths count bytes, not characters. |
| [Binary dimensions](binary_dimensions.yom) | `yom run examples/binary_dimensions.yom` | Writes or replaces `dimensions.bin` in the working directory, then reads `640` and `480`. The test checks a missing height without writing a file. |

## Choosing how to handle failure

* **Absence is normal:** [search](core/sorting_searching.yom) returns
  `Option[int]`. Before, callers compared an index with `-1`. Now only
  `Option.Some(index)` gives the caller an index; `Option.None` prints
  `Not found`. `Equatable` says exactly what the search needs from an item.
* **The reason matters:** [division](core/calculator.yom) distinguishes zero
  from overflow. [Withdrawals](core/bank_account.yom) return a typed error
  and keep the balance available. [Loan summaries](core/loan_repayment.yom)
  return a message when the term is invalid. Use `match` to decide what
  the user sees, recover locally or translate between different error types.
* **The caller already handles this error:** in the [interactive calculator](interactive/calculator.yom),
  `let dividend = read_number()?` passes an `InputError` back unchanged.
  A failed read stops before the next prompt. `?` needs the exact same
  error type; a `bytes.ByteError` does not become a `FileError`.
* **The caller must uphold a rule:** [grades](core/student_grades.yom)
  checks input before calling `grade_for`. Calling it with 105 would break
  `requires`, not return a bad grade. [Inventory](core/inventory_tracker.yom)
  keeps stock nonnegative with an `invariant`; `ensures` compares exit stock
  to `old(self.quantity)` at entry. A failed sale is normal; selling zero
  is a programmer error. Use `assert` for a local fact, such as a successful
  byte write reading back unchanged. Failed checks abort; they are not retries.
* **A local decision is enough:** the [cart](core/shopping_cart.yom)
  rejects an oversized discount and tries the next offer. No error type
  is needed to continue within the same function.

The [Core guide](core/README.md) has all seven commands and exact outputs.
Each Core file also has a test; try `yom test examples/core/inventory_tracker.yom`.

## Programs that talk to the host

| Guide and source | Try it | Expected result |
|---|---|---|
| [Interactive](interactive/README.md): [divide](interactive/calculator.yom), [grade](interactive/student_grades.yom) | `yom run examples/interactive/calculator.yom` or `yom run examples/interactive/student_grades.yom` | Enter 12 then 3 for `4`, or 90 for `A`. |
| [Restock](restock/README.md): [main](restock/main.yom), [stock](restock/stock/lib.yom) | `yom run examples/restock/main.yom -- 12 Tea 5` | `Tea: order 7`; this form ignores settings. |
| [Task Manager](task_manager/README.md): [main](task_manager/src/main.yom), [task_core](task_manager/task_core/src/lib.yom) | `yom test examples/task_manager/src/main.yom` | Two passing tests. Follow the guide to persist and search tasks. |
| [SQLite inventory](sqlite_inventory/README.md): [main](sqlite_inventory/main.yom) | `yom run examples/sqlite_inventory/main.yom` | Usage without arguments. Follow the guide for the three-request report. |

The CLI runs native programs. Driver tests can inject input and arguments
into the MIR interpreter, but a real terminal's prompt timing, native process
launch and filesystem permissions depend on the host. The SQLite session
needs Python 3 with SQLite and a database even when testing via the interpreter.
