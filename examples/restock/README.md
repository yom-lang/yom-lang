# Restock

Run from the repository root with an Alpha 4 development compiler:

```powershell
yom run examples/restock/main.yom -- 12 "Green tea" 5
```

`Green tea: order 7` means you need seven more units to reach twelve.
The three arguments are target quantity, item name and current quantity.
The local `stock` package computes the order quantity. This version reads
the target from the command line on every run.
