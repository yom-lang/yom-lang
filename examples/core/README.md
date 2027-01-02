# Seven Core applications

Run these from the repository root with the current `yom`. Each file
has fixed inputs, prints the transcript below and exits 0 without stderr.
Use `yom check examples/core/calculator.yom` to check a file or
`yom test examples/core/calculator.yom` to run its boundary test.
The [driver tests](../../crates/yom-driver/tests/core_applications.rs)
compare each transcript with both interpreted and native execution.

Read `main` first. `let` binds a value once, `var` allows changes, and
`move` transfers ownership into a collection. Where a loop once advanced
an index just to read each record, `for item in items` now borrows each
record in turn. Sorting still uses indices because it exchanges neighbours.
All money is in integer cents. Integer division truncates toward zero;
checked arithmetic still traps on overflow. A handled error prints a
message or a status, unlike a broken contract, which aborts.

## 1. calculator.yom

```text
yom run examples/core/calculator.yom
```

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

`quotient` returns `DivisionError.ZeroDivisor` or `DivisionError.Overflow`
before calling `divide`. The minimum signed integer divided by −1 would
overflow. Calling `divide` or `remainder` directly with zero would break
`requires b != 0`. Change operation 9 to 2 to select subtraction.

## 2. bank_account.yom

```text
yom run examples/core/bank_account.yom
```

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

The display still prints `false`, but the method now returns
`WithdrawalError.InsufficientFunds`. The `Result.Err` postcondition
checks the balance against its entry value. On `Result.Ok` it must drop
by the requested amount. Zero amounts violate the caller's precondition;
a negative balance would violate the account invariant.

## 3. student_grades.yom

```text
yom run examples/core/student_grades.yom
```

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

Scores must be 0–100. The grade thresholds 90, 80, 70 and 60 are
inclusive. `main` rejects 105 before `grade_for` and checks for an empty
list before dividing the total by `students.len()`.

## 4. inventory_tracker.yom

```text
yom run examples/core/inventory_tracker.yom
```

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

Previously `try_sell` required a positive amount but did not specify
what its Boolean meant. Three independent checks now tie success to
sufficient entry stock, subtract exactly the amount on success and
preserve stock on failure. With one pen, selling two leaves one; selling
one leaves zero. Selling zero breaks `requires`, just like restocking
zero. The item invariants rule out negative stock and prices.

## 5. shopping_cart.yom

```text
yom run examples/core/shopping_cart.yom
```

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

Each line shows name, quantity, unit price and line total. The invalid
discount leaves the subtotal available for the promo. Tax is
`1048 * 800 / 10000`, or 83 cents after truncation. Negative prices
or quantities break the line-total preconditions.

## 6. sorting_searching.yom

```text
yom run examples/core/sorting_searching.yom
```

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

`sort` mutates a five-integer array, shortening each pass so the right
neighbour stays in bounds. `find` borrows a list of any length and needs
only `Equatable`. It returns the first matching zero-based index or
`Option.None`, including for an empty list. No negative index is needed.

## 7. loan_repayment.yom

```text
yom run examples/core/loan_repayment.yom
```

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

At 850 basis points (8.50%) the monthly interest is always calculated
on the original principal, not the remaining balance. Monthly interest
is truncated before multiplication by the term. `summarize` rejects
nonpositive terms before calling `total_interest_cents` or dividing.
The lower-level function still requires a positive term.
