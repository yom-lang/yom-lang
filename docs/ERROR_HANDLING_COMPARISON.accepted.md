# Error handling in Yom and Go

**Design discussion · 1 January 2027 · Yom `dx/alpha5` at `82e3188`**

This note compares current behavior and proposes improvements. It is not a
specification, an approved ADR or a roadmap commitment. Examples marked
**proposal** are sketches, not available syntax. Other examples illustrate
current rules; some omit imports, helper definitions and application types.
The snippets have not been compiled as a suite.

## Recommendation

Keep `Result[T, E]`, mandatory handling, exact-type `?` and exhaustive
matching. Make it easier to translate an error without losing its cause,
explain what failed, and report it once at the application boundary.

Go makes it cheap to combine unrelated failures. Yom makes it clear which
failures a caller must account for. The practical test for Yom is whether
developers can keep those guarantees without resorting to strings or deeply
nested matches.

| Concern | Go | Yom today |
|---|---|---|
| Success and failure | Usually `(T, error)`; convention defines valid combinations | `Result.Ok(T)` or `Result.Err(E)` |
| Ignoring failure | Calls can discard returns; linters help | `E2025` rejects unaccounted-for Results |
| Propagation | Explicit `if err != nil` and return | `?` when error types agree |
| Different error types | Concrete types satisfy `error` | Explicit translation, usually `match` |
| Recovery | `if`, type switches, `errors.Is` and `errors.As` | Exhaustive matching on closed variants |
| Context | `%w` wrapping preserves an inspectable cause | Application-defined payloads/wrappers modeled by hand; no standard context/report type today |
| Multiple failures | `errors.Join` | Model a collection or aggregate explicitly |
| Partial success | A value and an error may both be meaningful | Model partial progress in the outcome |
| Absence | Often `nil` or a separate boolean | `Option[T]` |
| Cleanup | `defer`; handle cleanup failures separately | Owned resources and `with`; close hook is not fallible |
| Programming defects | Panic; limited recovery via deferred `recover` | Contracts and traps, distinct from recoverable errors |
| Application boundary | `main` handles or delegates reporting | `main` returns `void` or `int` |

## 1. A failure must not look like a valid zero

Go permits this ordinary return convention:

```go
func divide(a, b int) (int, error) {
    if b == 0 {
        return 0, errors.New("division by zero")
    }
    return a / b, nil
}

func example() {
    value, _ := divide(10, 0)
    fmt.Println(value) // 0, even though division failed
}
```

The correct caller checks `err` before using the quotient. The compiler
does not enforce that relationship. Yom puts the relationship in the type:

```yom
enum MathError:
    DivisionByZero
    Overflow

fn divide(a: int, b: int) -> Result[int, MathError]:
    if b == 0:
        return Result.Err(MathError.DivisionByZero)
    if a == -9223372036854775808 and b == -1:
        return Result.Err(MathError.Overflow)
    return Result.Ok(a / b)

fn main():
    match divide(10, 0):
        case Result.Ok(value):
            print(value)
        case Result.Err(error):
            match error:
                case MathError.DivisionByZero:
                    print("Cannot divide by zero")
                case MathError.Overflow:
                    print("Quotient outside the integer range")
```

The overflow guard matters in Yom. Go defines a special result for signed
minimum divided by `-1`; the two examples compare failure representation,
not identical arithmetic semantics.

### Mandatory handling is stronger than an unused-variable check

```go
saveUser() // legal even when saveUser returns an error
fmt.Println("Saved")
```

For a Yom `save_user()` returning `Result[void, DatabaseError]`:

```yom
save_user()                       # rejected: E2025
let outcome = save_user()         # also rejected if never handled
```

```yom
fn save_and_confirm() -> Result[void, DatabaseError]:
    save_user()?
    print("Saved")
    return Result.Ok()
```

Yom checks for lost outcomes at overwrites, branches, loops, returns and
early `?` exits. Matching, compatible propagation, returning, transferring
responsibility or storing the outcome in an aggregate can satisfy the rule.
`discard_result(save_user())` explicitly opts out. This checks accounting,
not the wisdom of the recovery action or whether a stored outcome is ever
usefully acted on. Keep `E2025` an error.

## 2. Same-type propagation is already concise

Go makes every early return explicit:

```go
func readNumber(r *bufio.Reader) (int, error) {
    text, err := r.ReadString('\n')
    if err != nil {
        return 0, err
    }
    return strconv.Atoi(strings.TrimSpace(text))
}
```

The example focuses on control flow; a production reader should decide
whether to accept a final unterminated line. Yom's calculator uses:

```yom
import std.io
import std.convert

fn read_number() -> Result[int, InputError]:
    let text = io.read_line()?
    return convert.parse_int(text)
```

Both operations use `InputError`. The success types may differ. `?`
evaluates its operand once, extracts success or returns the error through
the ordinary cleanup and postcondition path. It does not convert errors,
unwrap `Option`, bypass ownership checks or catch traps.

### Flatten the successful path today

The calculator matches once for the dividend and again for the divisor,
repeating the input error handler. Go's guard clauses avoid that nesting.
Yom can move the fallible sequence into a helper and match once at the edge.
**Illustrative only — the `calculate()` helper and `main() -> int` wrapper
below are not in `examples/interactive/calculator.yom`:**

```yom
fn calculate() -> Result[int, InputError]:
    print("Dividend:")
    let dividend = read_number()?
    print("Divisor:")
    let divisor = read_number()?
    match divide(dividend, divisor):
        case Result.Ok(value):
            print(value)
            return Result.Ok(0)
        case Result.Err(error):
            print("Cannot represent this quotient")
            return Result.Ok(1)

fn main() -> int:
    match calculate():
        case Result.Ok(status):
            return status
        case Result.Err(error):
            print_input_error(error)
            return 1
```

Here `Ok(1)` means the CLI selected a failure exit status, not that division
succeeded. This is a boundary workaround, not a good domain API. A typed
`CalculationError` carrying either input or arithmetic failure would avoid
mixing calculation and reporting. That leads to the main usability gap.

## 3. Translating different errors without losing the cause

Go's common interface is small:

```go
type error interface {
    Error() string
}
```

This lets unrelated file, JSON and validation errors pass through one API.
`%w` adds context while retaining a cause that callers can inspect.

```go
func loadConfig(path string) (Config, error) {
    data, err := os.ReadFile(path)
    if err != nil {
        return Config{}, fmt.Errorf("reading configuration %s: %w", path, err)
    }
    var config Config
    if err := json.Unmarshal(data, &config); err != nil {
        return Config{}, fmt.Errorf("parsing configuration: %w", err)
    }
    if err := config.Validate(); err != nil {
        return Config{}, fmt.Errorf("validating configuration: %w", err)
    }
    return config, nil
}
```

This is straightforward, but the signature does not enumerate the possible
failures. Yom can expose them explicitly:

```yom
enum ConfigError:
    Read(FileError)
    Parse(JsonError)
    Validate(ValidationError)
```

Assume application helpers return `Result[string, FileError]`,
`Result[Config, JsonError]` and `Result[void, ValidationError]`. In a
function returning `Result[Config, ConfigError]`, `read_file(path)?` is
rejected with `E2005`. A payload variant does not imply automatic conversion.

**Current approach:** write an adapter per boundary or nest the matches.

```yom
fn read_config_text(path: string) -> Result[string, ConfigError]:
    match read_file(path):
        case Result.Ok(text):
            return Result.Ok(text)
        case Result.Err(error):
            return Result.Err(ConfigError.Read(error))
```

Adapters let `load_config` stay flat but repeat the same success arm. This
friction appears in `examples/task_manager/task_core/src/lib.yom`:

```yom
fn parse_int_field(record: string, index: int) -> Result[int, string]:
    let text = required_field(record, index)?
    match convert.parse_int(text):
        case Result.Ok(value):
            return Result.Ok(value)
        case Result.Err(error):
            return Result.Err("Invalid saved task file.")
```

The friendly message is reasonable. Translating to it here loses the
difference between invalid syntax and overflow before a caller can decide
what to do. A current-style, **partial** improvement — field parsing only,
not all of `decode_task` validation — is to retain the field and cause.
It inlines the `csv.field_at` match instead of propagating
`required_field(...)`, whose `Result[string, string]` error cannot flow
into `Result[int, TaskFileError]` with `?` (`E2005`):

```yom
enum TaskFileError:
    MissingField(int)
    InvalidNumber(int, InputError)

fn parse_int_field(record: string, index: int) -> Result[int, TaskFileError]:
    match csv.field_at(record, index):
        case Option.None:
            return Result.Err(TaskFileError.MissingField(index))
        case Option.Some(text):
            match convert.parse_int(text):
                case Result.Ok(value):
                    return Result.Ok(value)
                case Result.Err(error):
                    return Result.Err(TaskFileError.InvalidNumber(index, error))
```

This changes the helper's public contract for its callers; they must
translate or propagate the new type. It covers only one field's presence
and integer parsing — `decode_task` also checks the field count, a
non-empty title, the `0`/`1` flag and the id/priority ranges — so it is
not a complete `decode_task` conversion. It also shows why a unary
mapper is not enough here: `InvalidNumber(index, error)` needs the field
index in addition to the cause, so today's route is this explicit match
(or, under a future proposal, an adapter/closure that captures `index`).
It illustrates why preserving detail should be easier.

### Proposal (EH-02, not available today): start with `map_err`

```yom
fn load_config(path: string) -> Result[Config, ConfigError]:
    let data = read_file(path).map_err(ConfigError.Read)?
    let config = parse_config(data).map_err(ConfigError.Parse)?
    validate_config(config).map_err(ConfigError.Validate)?
    return Result.Ok(config)
```

Under this proposal, one new rule: `map_err` changes only the failure
payload. The operand evaluates once; on success it passes the value
through without calling the mapper; on failure it calls the mapper
exactly once, moving the error payload with no extra copy or double
drop. The following `?` still requires an exact error match. The same
pattern would work for file → JSON → database imports using
`ImportError.File`, `ImportError.Json` and `ImportError.Database`.

No `map_err` exists today, and the sketch above does not establish that
a variant constructor can be passed as a callable value:
`ConfigError.Read(error)` as an expression is current syntax, but
passing `ConfigError.Read` itself as the mapper is proposal-only.
Prefer a library implementation only if generic methods, the mapper's
ownership/evaluation rules and trait boundaries allow a named adapter
(or another explicitly passed mapper) — the bundled `std.result`
helpers today cover only the concrete `Result[int, InputError]` pair.
Otherwise compare a named adapter against new syntax before adding
compiler machinery. Do not infer conversions from matching payload
types: `ConfigError.Read(FileError)` and `ConfigError.Write(FileError)`
could both be valid, so the wrapper choice must stay explicit.

## 4. Error boundaries, reporting and inspection

Use narrow error types near the operation. A file reader should not
advertise database errors just because both appear in the same application.

```yom
enum UserError:
    NotFound(int)
    AccessDenied
    Storage(StorageError)

enum PaymentError:
    InvalidAmount
    InsufficientFunds
    ProviderUnavailable

enum AppError:
    User(UserError)
    Payment(PaymentError)
```

Translate at a real boundary. A public API can expose `StorageUnavailable`
without promising that callers can depend on a particular database driver.
Preserve internal detail for authorized diagnostics. Keep `Result[T, string]`
available for small programs, but prefer typed public errors and consider an
optional lint. Never decide whether to retry by comparing message text.

### Go: recover through a wrapper

```go
config, err := loadConfig(path)
if errors.Is(err, fs.ErrNotExist) {
    return defaultConfig(), nil
}
var pathErr *os.PathError
if errors.As(err, &pathErr) {
    log.Printf("operation failed: %s", pathErr.Op)
}
return config, err
```

`Is` tests for a matching error; `As` extracts a matching error type.
Neither makes the set of possible errors exhaustive. Match the intended
operation as well as the cause: a missing included file need not mean
the top-level configuration is optional.

### Yom: recover by category

```yom
fn print_input_error(error: InputError):
    match error:
        case InputError.EndOfInput:
            print("end of input")
        case InputError.Io:
            print("input error")
        case InputError.InvalidText:
            print("invalid text")
        case InputError.LineTooLong:
            print("line too long")
        case InputError.InvalidInteger:
            print("invalid integer")
        case InputError.Overflow:
            print("integer overflow")
```

An added variant can force callers to reconsider their recovery policy.
That is useful for correctness, but costly for public API evolution.

**Proposal: selective recovery** (unscheduled sketch), only if existing
matches and adapters — and any adopted EH-02 mapping — prove
insufficient. Here `NotFound` denotes the top-level file specifically.

```yom
let config = load_config(path) recover:
    case ConfigError.NotFound:
        default_config()
    else:
        propagate
```

This sketch assumes a different `ConfigError` with a dedicated `NotFound`
variant. Only that case defaults. Permission denial, malformed data and
unsupported versions still propagate. An unconditional `unwrap_or` would
hide all of them. Prefer a library `or_else` only if one were added and
read just as clearly; none is available today. This is recovery from a
`Result`, never from a contract violation.

### Proposal (EH-03, not available today): opt-in structured reports

```yom
fn start_server() -> Result[void, Report[AppError]]:
    let config = load_config("server.json").map_err(AppError.Config).context("Loading configuration")?
    return run_server(config).map_err(AppError.Server).context("Starting HTTP server")
```

Here the server's `AppError` has `Config` and `Server` variants.
`context` would create a report retaining the typed cause. Additional
context should extend the report, not flatten it into a string. EH-03
would be opt-in typed reporting/redaction: ordinary `Result` values stay
unchanged. Define ownership, ordering, allocation, redaction and
repeated wrapping before standardizing the API. Do not charge every
`Result[int, ParseError]` for a trace or context stack.

Example human rendering:

```text
CFG003: Invalid port
  While loading server configuration
  Received 70000; expected 1–65535
```

Example machine rendering:

```json
{
  "code": "CFG003",
  "category": "InvalidPort",
  "message": "Port must be between 1 and 65535",
  "received": 70000,
  "source": "server.json"
}
```

`CFG003` is an illustrative application code, not a Yom compiler diagnostic.
Keep machine identifiers stable and human text localizable. Consider a
standard renderer with `code`, `message`, `cause` and `context` accessors.
Do not expose credentials, raw request bodies or sensitive paths by default.
Report once at the boundary rather than logging the same error at every layer.

### Proposal (EH-04, not available today): fallible entry points

```yom
fn main() -> Result[void, AppError]:
    let config = load_config().map_err(AppError.Config)?
    let database = connect_database(config).map_err(AppError.Database)?
    return start_server(database).map_err(AppError.Server)
```

Not available at the pinned revision: `main` returns `void` or `int`
only. Under this proposal, success would exit `0`; a returned failure
would render once to standard error and exit with a defined nonzero
status. Retain `main() -> int` for custom policies. An ADR must specify
eligible error types, formatting failures, cleanup order, host parity
and exit codes. Do not turn traps into ordinary returned errors.

## 5. More than one outcome

### Independent failures: report them together

Go can collect all form errors in one pass:

```go
func validateUser(u User) error {
    var failures []error
    if u.Name == "" {
        failures = append(failures, errors.New("name is required"))
    }
    if u.Age < 18 {
        failures = append(failures, errors.New("minimum age is 18"))
    }
    return errors.Join(failures...)
}
```

`errors.Join` ignores nil errors and returns nil if there are no failures.
Yom can model a collection of typed errors. A convenience API could ensure
an error result is never an empty collection.

**Proposal:**

```yom
fn validate_user(user: User) -> Result[void, Errors[ValidationError]]:
    var errors = Errors[ValidationError]()
    if user.name == "":
        errors.add(ValidationError.MissingName)
    if user.age < 18:
        errors.add(ValidationError.InvalidAge(user.age))
    return errors.result()
```

Use `?` for dependent steps: parsing cannot proceed without input. Accumulate
independent form or configuration errors in deterministic order. Start with
an ordinary typed list if a new container adds no useful invariant.

### Partial success: preserve progress

```go
n, err := file.Read(buffer)
if n > 0 {
    process(buffer[:n])
}
if err != nil {
    return err
}
```

Returning on `err` before processing `n` can lose data. In Yom, a domain
enum can make each situation explicit:

```yom
enum ReadOutcome:
    Data(int)
    EndOfFile
    Partial(int, FileError)
    Failed(FileError)
```

Alternatively, keep mandatory Result accounting:

```yom
enum ReadError:
    Failed(FileError)
    Partial(int, FileError)
```

Use `Result[int, ReadError]` with a documented EOF convention. Specify
which bytes remain valid, whether the count was committed, and where a
retry resumes. The same principle applies to writes, batches and transfers.
An ordinary enum alone does not inherit `E2025`.

## 6. Cleanup is not the same as successful persistence

Go's `defer file.Close()` releases the handle but ignores the returned
error. A named return can preserve both write and close failures:

```go
func save(path string) (err error) {
    file, err := os.Create(path)
    if err != nil {
        return err
    }
    defer func() {
        err = errors.Join(err, file.Close())
    }()
    _, err = file.WriteString("Hello")
    return err
}
```

In Yom, ordinary `?` exits participate in deterministic resource cleanup.
The destruction hook `fn close(mut self)` does not return a `Result`.
It cannot by itself tell the caller that buffered data was persisted.

**Proposed API convention:** explicitly finish a fallible operation while
there is still a caller to handle the outcome.

```yom
fn save_document(path: string) -> Result[void, FileError]:
    var writer = open_writer(path)?
    writer.write("Hello")?
    writer.finish()?
    return Result.Ok()
```

```yom
fn create_user() -> Result[void, DatabaseError]:
    var tx = begin_transaction()?
    tx.insert_user()?
    tx.update_balance()?
    tx.commit()?
    return Result.Ok()
```

Specify who owns the handle after `finish` fails, whether retry is safe,
and what happens when both work and rollback fail. Cleanup must release
resources exactly once without accidentally committing. A successful close
does not necessarily guarantee durable storage. Do not promise rollback
after an uncertain remote commit.

## 7. Recoverable failure versus a broken contract

Use `Option` for normal absence, `Result` for expected failure, and
contracts for programmer obligations. A customer requesting too much money
is a normal business outcome, not grounds for aborting the application.

```yom
enum WithdrawalError:
    InvalidAmount
    InsufficientFunds

fn debit(balance: int, amount: int) -> int:
    requires amount > 0
    requires amount <= balance
    ensures result == balance - amount
    return balance - amount

fn withdraw(balance: int, amount: int) -> Result[int, WithdrawalError]:
    if amount <= 0:
        return Result.Err(WithdrawalError.InvalidAmount)
    if amount > balance:
        return Result.Err(WithdrawalError.InsufficientFunds)
    return Result.Ok(debit(balance, amount))
```

| Situation | Mechanism |
|---|---|
| Optional field absent | `Option` |
| Bad input, inaccessible file, unavailable database | `Result` |
| Caller violates an internal obligation | `requires` |
| Function breaks a promised guarantee | `ensures` |
| Protected state becomes invalid | `invariant` |
| Impossible internal condition | `assert` |
| Invalid index or unchecked integer division by zero | Runtime trap |

Go's `recover` can stop a panic when called directly by a deferred function
in the panicking goroutine. It is not the ordinary error channel. Do not
introduce general recovery that lets Yom continue after a violated contract.

**Current outcome-specific postconditions (ADR-025, P3.32).** A function
returning a canonical `Result[T, E]` can already guard each `ensures`
clause by the observed return tag — with no payload binding:

```yom
fn transfer(mut sender: Account, mut receiver: Account, amount: int) -> Result[void, TransferError]:
    requires amount > 0
    ensures Result.Ok: sender.balance == old(sender.balance) - amount
    ensures Result.Ok: receiver.balance == old(receiver.balance) + amount
    ensures Result.Err: sender.balance == old(sender.balance)
    ensures Result.Err: receiver.balance == old(receiver.balance)
```

The complete fixture is
`fixtures/phase-3/result-contracts/transfer.yom`. The selector binds no
payload and never moves or consumes the result — it only observes the
snapshotted return tag: only a compiler-known `Result[T, E]` return
(including `Result[void, E]`) qualifies, never a user enum named
`Result`. On the shared normal-exit path, after ordinary body cleanup
(including scoped-owner closes and `?` cleanup) and before exit
invariants and still-owned `take` drops, the matching clause runs
exactly once in source order among unconditional clauses. Explicit
`Ok`/`Err` returns and propagated `?` `Err` exits are normal returns
alike; the caller still owes its own handling of the returned `Result`
(`E2025`). A non-matching predicate is not evaluated — even if it would
trap — but it is still fully type-checked, and its `old(...)` captures
are still taken eagerly at entry after the preconditions, so an
unselected clause hides no static error. An unknown tag or non-`Result`
return is `E2027`; a selector in `requires`/`invariant` or a payload
pattern such as `Result.Ok(value):` is `E1101`.

These guards alone do not forbid an incorrect refusal with unchanged
balances, so the required success/error outcome must be required
separately when that matters. A failed network operation cannot always
promise unchanged remote state. The checks remain runtime checks:
never remove an unproven check or infer proof from a passing fixture.

**Research only: payload-binding selectors.** Binding `value`/`error`
in the guard — for example pseudocode `on Ok(value): ...`,
`on Err(error): ...` — is not ADR-025 syntax today. Any such design
would have to respect purity, ownership, supported `old` captures and
verification limits.

## 8. Diagnostics and teaching

For `E2025`, show the outcome origin and the point where it would be lost.
Suggest `?` only when the enclosing function is compatible. Offer a match
when recovery is needed. Make explicit discard available but not the default.

**Proposed diagnostic once EH-02 mapping exists (not current compiler output):**

```text
E2005: Cannot propagate FileError as ConfigError
    let data = read_file(path)?

Expected: ConfigError
Received: FileError

If this is a configuration read, consider:
    let data = read_file(path).map_err(ConfigError.Read)?
```

Do not suggest unavailable syntax today: until EH-02 is adopted, the
current `E2005` diagnostic for a mismatched `?` must not propose
`map_err`. If several variants could wrap the source, such as `Read`
versus `Write`, explain the ambiguity rather than choosing one
automatically. Keep diagnostic codes stable for editors and automated
tools.

Teach in this order: match a `Result`, propagate the same error with `?`,
translate a typed failure, add context, then report at the boundary. Avoid
teaching string comparison or unconditional fallback as ordinary recovery.

## 9. Proposed priorities and decision criteria

The approved baseline is current `Result`, exact-type `?`, mandatory
handling, error-exit cleanup and guarded `ensures` (Section 7). EH-02 to
EH-04 below are proposals, not adopted semantics, planning commitments
or promised APIs; each needs its own ADR proposal, refined work order
and approval before any implementation. Shorter error-handling syntax
stays deferred: `match` and `?` remain unchanged unless separately
approved.

| Proposal | Dependencies and decisions still needed | Acceptance gate |
|---|---|---|
| EH-02 explicit mapping and diagnostics (proposed) | Builds on the baseline above. Decide named adapter/library versus new syntax; mapper ownership and evaluation (operand once, success never calls the mapper, `Err` calls it exactly once moving the payload, no extra copy or double drop); wrapper choice stays explicit, never inferred (for example `Read` versus `Write`); diagnostics may suggest mapping only once adopted. Check generic/trait feasibility — `std.result` today covers only one concrete pair. | Task-file end-to-end goal below; mismatched `?` stays `E2005`, ambiguous wrappers stay errors, `E2025` unchanged, interpreter/native parity |
| EH-03 opt-in typed reporting and redaction (proposed) | Opt-in only: ordinary `Result` values stay unchanged, with no trace/context charge. Specify cause preservation through repeated context, ownership/allocation/order, stable codes, redaction of secrets, sensitive paths and bodies, and renderer accessors. Depends on a cause-preserving model such as EH-02, or an independent typed-report design. | Multiple contexts retain the typed cause; redaction holds; machine rendering stays stable; report once at the boundary |
| EH-04 fallible `main` (proposed) | Needs an entry-point ADR; reuses EH-03 rendering only if that is adopted. Specify eligible error types, success `0` and nonzero failure codes, render once to standard error, formatting-failure behavior and cleanup order. Retain `void`/`int` `main`; traps and contract failures are not swallowed. | Deterministic stream and exit status on Linux and Windows; cleanup exactly once |
| Unscheduled sketches and research | Selective recovery, explicit finalization conventions, error accumulation, partial-result conventions, later combinators (`map`, `and_then`, `or_else`, `unwrap_or`, `unwrap_or_else`, `inspect`, `inspect_err`), propagation traces, error-set inference and payload-binding selectors (Section 7). Do not schedule these or promise APIs. | Adopt only what proves clearer and safer than `match`, `?` or a named adapter; distinguish eager from lazy fallbacks |

**End-to-end goal for EH-02 (not current behavior):** in the real
task-file decode path, internal callers distinguish
`MissingField(index)` from `InvalidNumber(index, InvalidInteger)` and
`InvalidNumber(index, Overflow)`, while the boundary still shows one
friendly message. The remaining `decode_task` checks (field count,
title, flag and ranges) must be converted explicitly — the Section 3
sketch covers only field parsing.

### Cases to check before adopting any proposal

1. The operand evaluates once. A successful mapping never calls the
   mapper; failure maps exactly once, including owned payloads. No
   extra copy, double drop or hidden conversion.
2. Same-type `?` stays unchanged. Mismatched types and ambiguous
   wrappers remain errors without explicit translation. `E2025` still
   detects loss, including the caller's fresh obligation after a
   guarded-`ensures` function returns its `Result` (Section 7).
3. A missing optional file defaults; permission denial and corruption do
   not. A missing nested dependency is not mistaken for the top-level file.
4. A report retains typed causes through multiple contexts and redacts
   secrets. Text changes do not break machine consumers.
5. Validation covers zero, one and multiple failures. Partial reads preserve
   valid bytes; retries do not duplicate already committed writes.
6. Write failure, finish failure and simultaneous cleanup failure have a
   documented policy. Ordinary returns and `?` preserve cleanup and
   contracts; matching guarded `ensures` clauses run once after cleanup
   on `Ok`, explicit `Err` and propagated `Err` alike, while unselected
   clauses stay unevaluated but type-checked with eager `old` captures.
7. Entry points render once to the correct stream, with deterministic
   exit status on Linux and Windows and interpreter/native parity.
   Contracts and traps are not swallowed, and passing cases are not proof.

Compare each proposal with the smallest existing alternative. Prefer a
library convention to new syntax when equally clear. Semantic changes need
an ADR proposal, a scoped work order, independent review and applicable
remote validation before adoption.

## Sources

Yom repository paths at the revision above:

- `docs/CORE.md`, `docs/LANGUAGE.md`, `docs/DIAGNOSTICS.md` — current rules.
- `docs/ADR-018.md`, `docs/ADR-019.md`, `docs/ADR-020.md` — propagation,
  mandatory handling and typed input.
- `docs/ADR-021.md`, `docs/ADR-023.md`, `docs/CONTRACTS.md` — cleanup,
  scoped ownership and contract boundaries.
- `docs/ADR-025.md` — multiline clauses, guarded `Result.Ok:` /
  `Result.Err:` postconditions and failed-equality details.
- `docs/ADR-032.md` — generic/trait feasibility constraints for any
  library mapping proposal.
- `docs/stdlib/result.md` — concrete `Result[int, InputError]` helpers
  only; no general `map_err` today.
- `examples/interactive/calculator.yom` — same-type propagation and nested recovery.
- `examples/task_manager/task_core/src/lib.yom` — task-file translation.
- `fixtures/phase-3/result-contracts/transfer.yom` — guarded `ensures`
  example used in Section 7.

Go references:

- [Go specification: handling panics](https://go.dev/ref/spec#Handling_panics)
- [Go specification: integer operators](https://go.dev/ref/spec#Integer_operators)
- [Standard `errors` package](https://pkg.go.dev/errors)
- [`fmt.Errorf` and `%w`](https://pkg.go.dev/fmt#Errorf)
- [`io.Reader` and partial reads](https://pkg.go.dev/io#Reader)
- [Working with Errors in Go 1.13](https://go.dev/blog/go1.13-errors)
