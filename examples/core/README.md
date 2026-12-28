# Core Applications 01

Seven deterministic single-file Yom programs with fixed inputs. None of
them reads stdin, command-line arguments, files or the network, and each
one terminates quickly with exit status 0. All amounts of money are
integer cents and all rates are basis points (10000 basis points = 100%),
so every value in the expected output is exact.

Run from the repository root:

```text
rbuild cargo run --locked -p yom-cli -- check examples/core/<name>.yom
rbuild cargo run --locked -p yom-cli -- run examples/core/<name>.yom
```

`check` prints nothing and succeeds when the program is valid. The
`run` output shown for each program below is the program's stdout
exactly; build progress lines printed by the surrounding tooling are
not part of it. The tests in
`crates/yom-driver/tests/core_applications.rs` run every program through
both the reference MIR interpreter and the native pipeline, assert that
stdout and exit status are identical, and assert that the output matches
the expected blocks below:

```text
rbuild cargo test --locked -p yom-driver --test core_applications
```

## Limitations and workarounds in all seven programs

- `print` takes exactly one value and there is no string
  interpolation, so a label and an integer value are printed on one
  line only by converting the integer explicitly:
  `print("Total (cents): " + to_string(total))`. String concatenation
  (`+`) works only between strings. Boolean results are still
  printed on the line after their label, because `to_string` accepts
  only `int`.
- There is no recoverable error type yet (no `Result`), so handled
  application errors use `if` guards, boolean return values and printed
  error messages. These paths exit 0. In contrast, violating a
  `requires` clause, an invariant or an `assert`, dividing by zero, or
  overflowing an integer aborts execution; the examples guard before
  every such call instead of calling first and catching later.
- Integer division truncates toward zero. Money math therefore uses
  cents and basis points, and amounts are chosen to divide exactly
  where a clean result is wanted. Where they do not (calculator
  `20 / 6`, shopping-cart tax), the dropped remainder is called out.
- Arrays are fixed-size (`[T; N]`). Loop bounds and counts derived
  from an array use `len(values)`, which returns the array's fixed
  outer element count without consuming it; the count still appears
  once in the type (`[int; 5]`). Iteration is an indexed `while`
  loop; there is no for-each over a collection in these examples.
- Numbers print as raw integers: `12500` cents is printed as `12500`,
  with no decimal point, currency symbol or thousands separators.
- Inputs are literals in `main`. There is no text-to-number parsing
  because there is no input to parse yet, which is exactly the gap a
  minimum standard library should close next (see
  `planning/milestone-2/APPLICATIONS-01.md` follow-ups).

## Every-day simplicity changes (P3.22), before and after

Output change, applied exactly: relative to the earlier versions, each
colon-terminated label immediately followed by a standalone integer is
now on the same line with a single intervening space (for example
`Total (cents): 1131`). Booleans, unlabeled rows and error lines are
unchanged, as are all computed values. The representative source change
is:

```yom
# before
print("Total (cents):")
print(total_cents)
# after
print("Total (cents): " + to_string(total_cents))
```

One new rule a beginner must learn: `len` and `to_string` are ordinary
call syntax, not keywords. They are compiler-provided fallbacks, so a
user function, parameter or local with the same name wins and keeps its
existing meaning; unless a program declares its own, `len(a)` returns
the fixed element count of array `a` and `to_string(n)` returns the
decimal spelling of integer `n` as an ordinary owned string. `else if`
adds no new rule: it is the existing nested `if` inside `else:`, spelled
without the extra indentation, with each arm in its own scope.

| Program | Before | After | Readability assessment |
|---|---|---|---|
| `calculator` | Operation code and value on two lines; four nested `else: if …` levels for codes 1–4 | `Operation code: 9` on one line; one flat `else if` ladder | The dispatch reads top-to-bottom; the unknown-code case is the final `else`. Guarded division by zero is unchanged. |
| `bank_account` | Every balance label and amount on separate lines | Integer balances combined with their `(cents):` labels; `withdrew` booleans still on the next line | Each balance line states which balance it is; a reader need not pair adjacent lines by position. |
| `student_grades` | Grade ladder nested four deep; loop bound and average repeated the literal `5` | Flat `else if` grade ladder; `len(students)` bounds the loop and divides the average; totals combined with labels | Changing the fixed class size now means changing the array type and literal once; grade thresholds stay on the left edge where they can be adjusted and predicted (90/80/70/60). |
| `inventory_tracker` | Loop bounds repeated the literal `4`; unit/value totals on separate lines | Both loops bounded by `len(items)`; totals combined; low-stock and inventory rows unchanged | Adding an item updates the type and literal once instead of hunting loop bounds; item rows were already unlabeled and stay so. |
| `shopping_cart` | Loop bound repeated `3`; subtotal, discounts, tax and total each split across two lines | `len(cart)` bounds the loop; money labels combined with amounts | The money summary now reads as labelled amounts in order, which is how the calculation is explained. |
| `sorting_searching` | Array size `5`/`4` repeated in both loops and in `find`; `Original:`/`Sorted:`/`Found at index:` labels split from the first/index value | All bounds use `len(values)` (`len(values) - 1` for neighbours); `Original: 42`, `Sorted: 5` and `Found at index: 2` combine the label with the first value, remaining rows stay one per line | The sorted result `5 17 23 42 88` and found index `2` are preserved. Combining a loop's first row with its label is the one place the exact output rule needs the first element printed separately before the loop. |
| `loan_repayment` | Principal, rate, term and every payment figure split across two lines | Each `… (cents):`/`… (months):` label combined with its integer | The summary reads as a labelled table; the guarded invalid-term path is unchanged apart from its label line. |

No example needed a clone, a manual free or a weaker check for these
changes: `len` only reads its array, the `to_string` result is an
ordinary owned string dropped automatically, and `else if` arms keep
the scopes and checks of the nested form.

## 1. calculator.yom

Fixed arithmetic on 20 and 6, a guarded division by zero, and an
unknown operation code.

```text
rbuild cargo run --locked -p yom-cli -- run examples/core/calculator.yom
```

Expected output:

```text
20 + 6
26
20 - 6
14
20 * 6
120
20 / 6
3
20 % 6
2
20 / 0
Error: division by zero
Operation code: 9
Error: unknown operation
```

Failure cases:

- Handled (exit 0): `20 / 0` prints `Error: division by zero` because
  `main` checks the divisor before calling `divide`; operation code
  `9` matches no branch and prints `Error: unknown operation`.
- Aborts if unguarded: calling `divide(20, 0)` directly breaks its
  `requires b != 0` precondition and traps. Multiplying two very large
  integers would trap on checked integer overflow.
- Limitation shown: `20 / 6` is `3` with remainder `2` printed
  separately; there is no fractional result unless `float` is used.

## 2. bank_account.yom

An account with an invariant (`balance_cents >= 0`), a deposit and a
guarded withdrawal. Amounts are cents: the account starts at 12500
($125.00), deposits 2500, withdraws 4000, then tries to withdraw 20000.

```text
rbuild cargo run --locked -p yom-cli -- run examples/core/bank_account.yom
```

Expected output:

```text
Amina
Starting balance (cents): 12500
Balance after deposit (cents): 15000
Withdrew 4000 cents:
true
Balance after withdrawal (cents): 11000
Withdrew 20000 cents:
false
Balance after failed withdrawal (cents): 11000
```

Failure cases:

- Handled (exit 0): withdrawing 20000 from a balance of 11000 makes
  `try_withdraw` return `false` and leaves the balance at 11000.
- Aborts if unguarded: `deposit(0)` or `try_withdraw(0)` breaks
  `requires amount_cents > 0`; constructing an `Account` with a
  negative balance breaks the invariant. Both are programmer errors,
  distinct from the handled insufficient-funds case.
- Limitation shown: success/failure is a bare `bool`, so the caller
  cannot tell *why* a withdrawal failed without re-checking the
  balance. A `Result` type would carry that reason.

## 3. student_grades.yom

Five fixed students, each printed with a score and a letter grade
(A at 90+, B at 80+, C at 70+, D at 60+, otherwise F), followed by the
total, average, highest and lowest scores.

```text
rbuild cargo run --locked -p yom-cli -- run examples/core/student_grades.yom
```

Expected output:

```text
Amina
91
A
Ben
82
B
Chidi
73
C
Dana
64
D
Eli
55
F
Total score: 365
Average score: 73
Highest score: 91
Lowest score: 55
Invalid score: 105
Error: score out of range
```

Failure cases:

- Handled (exit 0): the score 105 is rejected by a range check in
  `main` and prints `Error: score out of range`.
- Aborts if unguarded: `grade_for(105)` breaks its
  `requires score <= 100` precondition.
- Limitations shown: the average is integer division (`365 / 5 = 73`
  is exact here; other totals would truncate). Highest and lowest are
  seeded from `students[0]`, so an empty class list would trap on
  indexing; the fixed array of 5 cannot be empty. The loop bound and
  the average now both use `len(students)`; the size `5` remains in
  the array type and literal.

## 4. inventory_tracker.yom

Four fixed items (name, quantity, price in cents). The backpack is
restocked by 7, 2 notebooks are sold, a sale of 5 mugs is refused,
and the program then prints the inventory, total units, total value
in cents, and every item with 5 or fewer units as low stock.

```text
rbuild cargo run --locked -p yom-cli -- run examples/core/inventory_tracker.yom
```

Expected output:

```text
Sold 2 notebooks:
true
Sold 5 mugs:
false
Error: insufficient stock
Inventory:
Notebook
10
350
Pen
50
125
Backpack
10
4999
Mug
0
899
Total units: 70
Total value (cents): 59740
Low stock (5 or fewer):
Mug
0
```

Failure cases:

- Handled (exit 0): selling 5 mugs when the quantity is 0 makes
  `try_sell` return `false`, prints `Error: insufficient stock`, and
  the mug quantity stays 0.
- Aborts if unguarded: `restock(0)` or `try_sell(0)` breaks
  `requires amount > 0`; an item constructed with a negative quantity
  or price breaks the struct invariant.
- Limitation shown: stock is a fixed array of 4 records; both loops
  now bound by `len(items)`, but adding a product still means editing
  the type and literal; there is no growable collection or map keyed
  by name yet. Because the records carry invariants, stock only
  changes through the `restock`/`try_sell` methods.

## 5. shopping_cart.yom

Three fixed cart lines with per-line totals, a subtotal, a rejected
discount, a valid discount, 8% tax (800 basis points) on the
discounted amount, and the final total. All money is integer cents.

```text
rbuild cargo run --locked -p yom-cli -- run examples/core/shopping_cart.yom
```

Expected output:

```text
Shopping cart:
Bread
2
250
500
Milk
1
199
199
Eggs
1
549
549
Subtotal (cents): 1248
Requested discount (cents): 5000
Error: discount exceeds subtotal
Discount (cents): 200
Tax (cents): 83
Total (cents): 1131
```

Failure cases:

- Handled (exit 0): a discount of 5000 against a subtotal of 1248 is
  rejected by the guard in `main`
  (`Error: discount exceeds subtotal`), the discount stays 0, and then
  a valid 200-cent discount is applied instead.
- Aborts if unguarded: `line_total_cents(-1, 250)` breaks its
  `requires quantity >= 0` precondition.
- Limitations shown: tax is `1048 * 800 / 10000 = 83`, rounded down
  from 83.84 cents by integer truncation; there is no rounding mode
  or fractional cent. There is also no way to enter a real discount
  code or quantity from outside the program, and no named discount
  type: the guard is repeated for the promo discount.

## 6. sorting_searching.yom

Bubble sort on the fixed array `[42, 17, 88, 5, 23]`, printing the
array before and after, then a linear search for 23 (found) and 99
(not found).

```text
rbuild cargo run --locked -p yom-cli -- run examples/core/sorting_searching.yom
```

Expected output:

```text
Original: 42
17
88
5
23
Sorted: 5
17
23
42
88
Search 23:
Found at index: 2
Search 99:
Not found
```

Failure cases:

- Handled (exit 0): searching for 99 makes `find` return -1 and the
  program prints `Not found`. Absence is reported by the sentinel
  index -1, not by an `Option` value.
- Aborts if unguarded: indexing outside `0..5` traps on the bounds
  check. The sort only ever compares `values[neighbour]` with
  `values[neighbour + 1]` for `neighbour < len(values) - 1`, so it
  stays in bounds.
- Limitations shown: the search is linear even though the array is
  sorted, and the array size 5 is still written in the type, the
  literal and `find`'s parameter type, although every loop bound now
  uses `len(values)`. Sorting mutates the array in place in `main`;
  `find` takes the array by value to read it.

## 7. loan_repayment.yom

A simple-interest summary for a principal of 1200000 cents ($12,000)
at 850 basis points (8.50%) over 12 months: monthly interest, total
interest, total repayment and the monthly payment. All amounts
divide exactly, so the integer results lose nothing to truncation.

```text
rbuild cargo run --locked -p yom-cli -- run examples/core/loan_repayment.yom
```

Expected output:

```text
Principal (cents): 1200000
Annual rate (basis points): 850
Term (months): 12
Monthly interest (cents): 8500
Total interest (cents): 102000
Total repayment (cents): 1302000
Monthly payment (cents): 108500
Invalid term (months): 0
Error: term must be positive
```

Failure cases:

- Handled (exit 0): a term of 0 months is guarded in `main` before
  any division by the term, prints `Error: term must be positive`,
  and no payment figures are produced for that case.
- Aborts if unguarded: `total_interest_cents(1200000, 850, 0)` breaks
  its `requires term_months > 0` precondition; dividing by the term
  without the guard would trap as division by zero.
- Limitations shown: this is simple interest on the original
  principal, not an amortising loan (a real loan recomputes interest
  on the falling balance). Amounts that do not divide evenly lose
  remainder cents to integer truncation, and there is no date or
  schedule output because there is no time or formatting support yet.
