//! Explicit offline SDK qualification; no provider preparation in the driver.

use std::process::Command;

#[test]
fn f08_sdk() {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let status = Command::new(python)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "../../native-lab/sdk/yni/check4.py"])
        .status()
        .expect("Python 3 is required for F08 SDK probes");
    assert!(status.success(), "F08 SDK probes failed: {status}");
}
