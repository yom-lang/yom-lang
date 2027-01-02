# Restock

Run from the repository root with the current development compiler:

```powershell
yom run examples/restock/main.yom -- 12 "Green tea" 5
```

`Green tea: order 7` means you need seven more units to reach twelve.
The three arguments are target quantity, item name and current quantity.
The local `stock` package computes the order quantity. To reuse a target:

```powershell
$env:RESTOCK_SETTINGS = "tea target.txt"
yom run examples/restock/main.yom -- --set-target 12
yom run examples/restock/main.yom -- "Green tea" 5
```

Only `--set-target` creates or overwrites the file. The default is
`restock.target` in the working directory when `RESTOCK_SETTINGS` is unset.
The file contains compact JSON configuration such as `{"target":12}` with
no trailing newline. Reading missing, malformed or out-of-range settings
reports a typed recovery message and leaves the file untouched. The
three-argument form bypasses settings entirely.

`direct_order` uses `?` for both integer parses. Bad text is an `InputError`,
not a made-up negative quantity. The settings path first checks the file:
invalid JSON and an absent or negative target all print `Invalid saved target.`
Only then does it check current stock. [The stock package](stock/lib.yom)
requires nonnegative counts and guarantees zero when already stocked, or
exactly the shortfall otherwise.
