//! Shared inputs and exact UTF-8 output for the three argument entry paths.

#[cfg(feature = "env-fixture")]
use std::ffi::OsString;
use std::path::PathBuf;

pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../yom-driver/tests/fixtures/os_env")
        .join(name)
}

#[cfg(feature = "env-fixture")]
pub fn cases(mut run: impl FnMut(&str, &[OsString], &str)) {
    run("show.yom", &[], "0\n");
    run(
        "show.yom",
        &["", "a b", "雪", "--flag"].map(OsString::from),
        "4\n\na b\n雪\n--flag\n",
    );
    run(
        "show.yom",
        &["--", "a\"b", "a b\\", "🌱"].map(OsString::from),
        "4\n--\na\"b\na b\\\n🌱\n",
    );
    run("owners.yom", &["start".into()], "8\nfirst\nsecond\n");
    for file in ["app/main.yom", "app/reversed.yom"] {
        run(file, &["雪".into()], "雪\n");
    }
    run("invalid.yom", &["ok".into()], "1\n1\n");
    for index in 0..3 {
        let mut args = ["first", "middle", "last"].map(OsString::from);
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            args[index] = OsString::from_vec(vec![b'a', 0xff]);
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            args[index] = OsString::from_wide(&[65, 0xd800]);
        }
        run("invalid.yom", &args, "InvalidText\nInvalidText\n");
    }
}
