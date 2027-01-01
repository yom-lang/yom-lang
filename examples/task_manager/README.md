# Task Manager

A persistent command-line task manager built with Alpha 5 Yom. The app uses
the local `task_core` package for task records, invariants, contracts, the
`Display` protocol on `Task`, bounded generic algorithms over `List[Task]`,
CSV record encoding, and text helpers from `std.string`.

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

`TITLE` must be non-empty after trimming and cannot contain a newline.
`PRIORITY` is an integer from 1 (low) to 3 (high). Commands print recoverable
messages for invalid input and exit with status 0.

Tasks are stored one CSV record per line in `tasks.csv` in the working
directory, or in the file named by `TASK_MANAGER_FILE`:

```text
1,Write release notes,0,2
2,"Ship ""v1"", carefully",1,3
3,Buy milk,0,1
```

The title is quoted by `std.csv.quote_field`; commas and double quotes round
trip exactly. The status is `0` for open and `1` for done. The app validates
the whole file before changing it and reports `Invalid saved task file.` for
malformed content without overwriting the file.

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
