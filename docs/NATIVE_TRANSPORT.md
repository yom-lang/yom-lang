# Native transport: schema 4 scalar operations

Before this route, a schema 4 descriptor was rejected at import. With an
already prepared `picture` provider, an ordinary caller can now write:

```yom
import picture
fn main():
    match picture.version():
        case Result.Ok(version):
            print(version)
        case Result.Err(error):
            print(error.code)
```

The result here is `Result[i32, picture.NativeFailure]`. A relay can return
that same type or propagate with `?`. Another package's `NativeFailure` is
not interchangeable, even with identical fields. `kind` distinguishes
`Transport`, `Protocol` and `Domain`; `detail` is an owned `Option[buffer]`.
`Some` with zero bytes differs from `None`. No new syntax, implicit exception
or beginner rule is required: use ordinary imports, matching and ownership.
Legacy descriptors retain their existing result types.

## Boundary and lifetime

The driver validates the descriptor, target, artifact hash and embedded
plan marker without running a provider build. A marker checks agreement,
not provider trust. Native code runs in process. Only scalar and void
successes are enabled. See [ADR-048](ADR-048.md) for wire rules.

An operation ID identifies a verified plan, not a source location. The
checker binds the package declarations in the importing symbol space.
Verification checks operation sites, the result graph and cleanup locations
before code generation. The interpreter does not execute foreign calls.

The provider receives read-only inputs and a caller-owned frame for one
call. Neither slice pointers nor the frame may be retained. Nonzero status
bypasses frame decoding. Status 1–3 gives Transport; unknown status or
malformed active data gives Protocol. A valid Domain detail is copied before
publication. Protocol rejection releases provisional owners and scratch;
otherwise scratch remains private until scope cleanup. Returned values never
borrow it. Allocation failure remains a runtime trap, not a provider error.
