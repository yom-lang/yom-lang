# Task Manager

A persistent command-line task manager built with Alpha 5 Yom. The app uses
the local `task_core` package for task records, invariants, contracts, the
`Display` protocol on `Task`, bounded generic algorithms over `List[Task]`,
CSV record encoding, and text helpers from `std.string`.

Trace `remove` in [main](src/main.yom): `parse_id`, `load_into` and
`task_core.require_index` all return errors as strings, so `?` stops the
command before saving if any step fails. [The library](task_core/src/lib.yom)
keeps `task_index` for callers that want a position or `-1`. Removing a
task requires a match, so the wrapper turns absence into `Task ID not found.`
with the requested number in place of `ID`. Listing borrows tasks; marking
one done uses `for mut` to change it in place.

Run from the repository root with a development compiler:

```powershell
yom check examples/task_manager/src/main.yom
yom test examples/task_manager/src/main.yom
yom run examples/task_manager/src/main.yom -- add "Write release notes" 2
yom run examples/task_manager/src/main.yom -- list
```

`yom build -o task_manager examples/task_manager/src/main.yom` produces a
standalone native executable. The project resolves `task_core` from
`examples/task_manager/yom.toml` without network access; editing
`task_core/src/lib.yom` is visible on the next normal build. Two builds of the
same manifest produce executables that read and write the same persisted
format and produce identical command output.

## Commands

```text
task add TITLE PRIORITY
task list
task done ID
task remove ID
task search TEXT
task stats
```

`TITLE` must be non-empty after trimming and cannot contain an LF newline;
Yom source string literals cannot spell CR directly, and the line format is
LF-separated. `PRIORITY` is an integer from 1 (low) to 3 (high). `search`
trims its query and matches titles case-sensitively. Commands print
recoverable messages for invalid input and exit with status 0.

Tasks are stored one CSV record per LF-separated line in `tasks.csv` in the
working directory, or in the file named by `TASK_MANAGER_FILE`:

```text
1,Write release notes,0,2
2,"Ship ""v1"", carefully",1,3
3,Buy milk,0,1
```

The title is quoted by `std.csv.quote_field`; commas and double quotes round
trip exactly, while embedded newlines are rejected on add and the line format
is LF-only. The status is `0` for open and `1` for done. Task IDs must be
between 1 and 9223372036854775806; adding beyond that range reports `Task ID
limit reached.` without changing the file. The app validates the whole file
before changing it, including duplicate IDs and malformed CSV records, and
reports `Invalid saved task file.` for malformed content without overwriting
the file. File access/encoding failures report their specific file error, and
`remove` prints its success message only after the updated file was written.
An unset `TASK_MANAGER_FILE` uses `tasks.csv`; an empty value is treated as a
path and reports `Invalid task file path.`, while an unreadable native
environment value reports `Could not read TASK_MANAGER_FILE.` without touching
any file. Listing a missing file reports no tasks and does not create it.

## Example session

```text
$ yom run examples/task_manager/src/main.yom -- add "Write release notes" 2
Added task 1.
$ yom run examples/task_manager/src/main.yom -- add 'Ship "v1", carefully' 3
Added task 2.
$ yom run examples/task_manager/src/main.yom -- add "Buy milk" 1
Added task 3.
$ yom run examples/task_manager/src/main.yom -- done 2
Completed task 2.
$ yom run examples/task_manager/src/main.yom -- list
#1 [ ] P2 Write release notes
#2 [x] P3 Ship "v1", carefully
#3 [ ] P1 Buy milk
2 open, 1 done
$ yom run examples/task_manager/src/main.yom -- stats
Tasks: 3 total, 2 open, 1 done
P1: 1
P2: 1
P3: 1
Unique titles: 3
Priority key sum: 6
Highest priority: 3
$ yom run examples/task_manager/src/main.yom -- search milk
#3 [ ] P1 Buy milk
1 match(es).
$ yom run examples/task_manager/src/main.yom -- remove 3
Removed task 3: Buy milk
```

The app keeps `List[Task]` read and `for mut` iteration, `Map[int, int]` and
`Set[string]` operations, text search, contracts/invariants, generic trait
bounds, CSV persistence, and environment/argument handling in one acceptance
project for Alpha 5.
