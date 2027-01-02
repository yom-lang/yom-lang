//! Runs the handwritten F08 ABI probes with C and Rust each acting as caller and provider.

use std::process::Command;

#[test]
fn handwritten_abi_oracles() {
    let python = if cfg!(windows) { "python" } else { "python3" };
    let status = Command::new(python)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-B", "../../native-lab/foundation/cases/F08/check.py"])
        .status()
        .expect("Python 3 is required for F08 ABI probes");
    assert!(status.success(), "F08 ABI probes failed: {status}");
}
