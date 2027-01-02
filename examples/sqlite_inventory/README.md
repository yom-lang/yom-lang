# SQLite inventory report (interactive child processes, ADR-031)

`main.yom` spawns Python 3 once, keeps the worker alive across three
requests, and consumes each reply before sending the next request.
The worker (`worker.py`, Python standard library only) answers from a
read-only SQLite database. Stderr notes from the worker are printed as
`worker: ...` lines before the stdout answer they precede; closing
stdin gets a farewell line, and `finish` reports the exit status.

In [the client](main.yom), `total_message` uses `?` to stop at the first
missing or invalid number. `print_total` handles the error by showing the
original line. A malformed reply is different from a broken pipe: the
former leaves the session running, while a failed exchange returns and
the owned child is cancelled and reaped. The pump handles partial lines
and drains stderr as well as stdout.

The database needs one table:

```sql
CREATE TABLE items (
    name TEXT NOT NULL,
    quantity INTEGER NOT NULL,
    price_cents INTEGER NOT NULL
);
```

## Run

Pass the absolute path of a Python 3 executable (the spawn call never
searches `PATH`), the worker script, and the database. On Windows
PowerShell:

```powershell
$python = (Get-Command python3 -ErrorAction SilentlyContinue).Source
if (-not $python) { $python = (Get-Command python).Source }
yom run examples/sqlite_inventory/main.yom -- $python examples/sqlite_inventory/worker.py inventory.db
```

On Linux:

```sh
yom run examples/sqlite_inventory/main.yom -- "$(command -v python3)" examples/sqlite_inventory/worker.py inventory.db
```

Output for four items (Green tea ×5 @1299¢, Black tea ×0 @999¢,
Cups ×12 @499¢, Sugar ×3 @199¢):

```text
worker: total query ok
Items: 4, units: 20
worker: low query ok
Low stock: LOW 5 Black tea=0,Sugar=3
worker: value query ok
Stock value: 130 dollars 80 cents
worker: stdin closed
Worker answered 3 requests
Worker exited: 0
```

## Protocol

One request per line on the worker's stdin, one reply per line on its
stdout, and a short note on stderr before every reply:

| Request | Reply |
|---|---|
| `TOTAL` | `TOTAL <units> <items>` |
| `LOW <n>` | `LOW <n> <name>=<qty>,...` (`-` when nothing is below `n`) |
| `VALUE` | `VALUE <sum of quantity * price_cents>` |
| stdin EOF | `BYE <answered requests>` then exit 0 |

Chunks may split lines, so the Yom side buffers bytes from both
streams and decodes only complete lines. If the worker does not answer
(an empty or missing database path is reported by the worker first),
the program prints what happened and stops; dropping the child cancels
and reaps it.
