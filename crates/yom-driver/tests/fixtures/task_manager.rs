use std::fs;
use std::path::Path;

#[cfg(unix)]
pub fn make_readonly(path: &Path) -> fs::Permissions {
    use std::os::unix::fs::PermissionsExt;
    let original = fs::metadata(path).expect("metadata").permissions();
    let mut readonly = original.clone();
    readonly.set_mode(original.mode() & !0o222);
    fs::set_permissions(path, readonly).expect("set readonly");
    original
}

#[cfg(windows)]
pub fn make_readonly(path: &Path) -> fs::Permissions {
    let original = fs::metadata(path).expect("metadata").permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(path, readonly).expect("set readonly");
    original
}

pub fn restore_permissions(path: &Path, permissions: fs::Permissions) {
    fs::set_permissions(path, permissions).expect("restore permissions");
}

pub fn permission_failure_is_enforced(probe: &Path) -> bool {
    fs::write(probe, "probe").expect("probe writes");
    let original = make_readonly(probe);
    let enforced = fs::OpenOptions::new().write(true).open(probe).is_err();
    restore_permissions(probe, original);
    enforced
}

fn expect(run: &mut impl FnMut(&[&str]) -> String, args: &[&str], expected: &str) {
    let actual = run(args);
    assert_eq!(actual, expected, "args {args:?}");
}

fn write_store(store: &Path, text: &str) {
    fs::write(store, text).expect("task store writes");
}

fn assert_store(store: &Path, expected: &str) {
    assert_eq!(
        fs::read_to_string(store).expect("task store readable"),
        expected
    );
}

pub fn run_task_manager_scenario(mut run: impl FnMut(&[&str]) -> String, store: &Path) {
    expect(&mut run, &["list"], "No tasks.\n0 open, 0 done\n");
    assert!(!store.exists(), "listing must not create the data file");

    expect(
        &mut run,
        &["add", "Write release notes", "2"],
        "Added task 1.\n",
    );
    expect(
        &mut run,
        &["add", "Ship \"v1\", carefully", "3"],
        "Added task 2.\n",
    );
    expect(&mut run, &["add", "Buy milk", "1"], "Added task 3.\n");
    expect(&mut run, &["add", "Buy milk", "2"], "Added task 4.\n");
    assert_store(
        store,
        "1,Write release notes,0,2\n2,\"Ship \"\"v1\"\", carefully\",0,3\n3,Buy milk,0,1\n4,Buy milk,0,2",
    );

    expect(
        &mut run,
        &["add", "   ", "2"],
        "A task title is required.\n",
    );
    expect(
        &mut run,
        &["add", "Bad priority", "4"],
        "Priority must be an integer from 1 to 3.\n",
    );
    assert_store(
        store,
        "1,Write release notes,0,2\n2,\"Ship \"\"v1\"\", carefully\",0,3\n3,Buy milk,0,1\n4,Buy milk,0,2",
    );

    expect(
        &mut run,
        &["list"],
        concat!(
            "#1 [ ] P2 Write release notes\n",
            "#2 [ ] P3 Ship \"v1\", carefully\n",
            "#3 [ ] P1 Buy milk\n",
            "#4 [ ] P2 Buy milk\n",
            "4 open, 0 done\n"
        ),
    );
    expect(&mut run, &["done", "99"], "Task 99 not found.\n");
    expect(
        &mut run,
        &["done", "abc"],
        "Task ID must be a positive integer.\n",
    );
    expect(&mut run, &["done", "2"], "Completed task 2.\n");
    assert_store(
        store,
        "1,Write release notes,0,2\n2,\"Ship \"\"v1\"\", carefully\",1,3\n3,Buy milk,0,1\n4,Buy milk,0,2",
    );
    expect(&mut run, &["done", "2"], "Task 2 is already done.\n");
    expect(
        &mut run,
        &["search", "milk"],
        "#3 [ ] P1 Buy milk\n#4 [ ] P2 Buy milk\n2 match(es).\n",
    );
    expect(
        &mut run,
        &["search", "Ship"],
        "#2 [x] P3 Ship \"v1\", carefully\n1 match(es).\n",
    );
    expect(&mut run, &["search", "zzz"], "0 match(es).\n");

    let stats = concat!(
        "Tasks: 4 total, 3 open, 1 done\n",
        "P1: 1\n",
        "P2: 2\n",
        "P3: 1\n",
        "Unique titles: 3\n",
        "Priority key sum: 6\n",
        "Highest priority: 3\n"
    );
    expect(&mut run, &["stats"], stats);

    expect(&mut run, &["remove", "99"], "Task 99 not found.\n");
    expect(
        &mut run,
        &["remove", "1"],
        "Removed task 1: Write release notes\n",
    );
    expect(
        &mut run,
        &["list"],
        concat!(
            "#2 [x] P3 Ship \"v1\", carefully\n",
            "#3 [ ] P1 Buy milk\n",
            "#4 [ ] P2 Buy milk\n",
            "2 open, 1 done\n"
        ),
    );
    expect(
        &mut run,
        &["remove", "2"],
        "Removed task 2: Ship \"v1\", carefully\n",
    );
    expect(&mut run, &["remove", "3"], "Removed task 3: Buy milk\n");
    expect(&mut run, &["remove", "4"], "Removed task 4: Buy milk\n");
    assert_store(store, "");
    expect(&mut run, &["list"], "No tasks.\n0 open, 0 done\n");

    let usage =
        "Usage: task add TITLE PRIORITY | list | done ID | remove ID | search TEXT | stats\n";
    expect(&mut run, &["unknown"], usage);
    expect(&mut run, &[], usage);

    write_store(store, "bad");
    expect(&mut run, &["list"], "Invalid saved task file.\n");
    assert_store(store, "bad");

    let duplicate_ids = "1,One,0,1\n1,Two,0,2";
    write_store(store, duplicate_ids);
    for args in [
        &["list"][..],
        &["done", "1"],
        &["remove", "1"],
        &["add", "Next", "1"],
    ] {
        expect(&mut run, args, "Invalid saved task file.\n");
        assert_store(store, duplicate_ids);
    }

    let max_id = "9223372036854775807,Overflow,0,1";
    write_store(store, max_id);
    for args in [
        &["list"][..],
        &["done", "1"],
        &["remove", "1"],
        &["add", "Next", "1"],
    ] {
        expect(&mut run, args, "Invalid saved task file.\n");
        assert_store(store, max_id);
    }

    let near_limit = "9223372036854775806,Near limit,0,1";
    write_store(store, near_limit);
    expect(
        &mut run,
        &["list"],
        "#9223372036854775806 [ ] P1 Near limit\n1 open, 0 done\n",
    );
    expect(&mut run, &["add", "Next", "1"], "Task ID limit reached.\n");
    assert_store(store, near_limit);

    let malformed_later = "1,One,0,1\n2,Bad,maybe,2";
    write_store(store, malformed_later);
    for args in [&["add", "Next", "1"][..], &["done", "1"], &["remove", "1"]] {
        expect(&mut run, args, "Invalid saved task file.\n");
        assert_store(store, malformed_later);
    }
}
