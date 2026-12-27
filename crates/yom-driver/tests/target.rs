//! Driver target-selection tests: default Linux behaviour, Windows naming
//! metadata, and rejection of a mismatched runtime before linking.

use std::path::{Path, PathBuf};

use yom_driver::target::{
    DEFAULT_TARGET, Target, check_runtime_matches, default_output_path,
    default_output_path_for_target, ensure_native_emission_supported, executable_file_name,
    parse_target, runtime_build_triple, runtime_target,
};

#[test]
fn default_target_is_the_preserved_linux_baseline() {
    assert_eq!(DEFAULT_TARGET, Target::LinuxX86_64);
    assert_eq!(
        parse_target("x86_64-unknown-linux-gnu"),
        Ok(Target::LinuxX86_64)
    );
    assert_eq!(
        parse_target("x86_64-pc-windows-msvc"),
        Ok(Target::WindowsX86_64)
    );
    assert!(parse_target("aarch64-unknown-linux-gnu").is_err());
    assert!(parse_target("").is_err());
}

#[test]
fn unknown_target_is_rejected_at_selection_with_its_triple() {
    let error = parse_target("bogus-target-triple")
        .expect_err("an unknown selection must be rejected before linking");
    let message = error.to_string();
    assert!(message.contains("unknown target"), "{message}");
    assert!(message.contains("bogus-target-triple"), "{message}");
}

#[test]
fn default_output_path_keeps_the_linux_layout() {
    let source = Path::new("examples").join("hello.yom");
    let expected = PathBuf::from("target")
        .join("x86_64-unknown-linux-gnu")
        .join("debug")
        .join("hello");
    assert_eq!(default_output_path(&source), expected);
    assert_eq!(
        default_output_path_for_target(Target::LinuxX86_64, &source),
        expected
    );
}

#[test]
fn windows_naming_is_described_from_the_same_descriptor() {
    let source = Path::new("examples").join("hello.yom");
    let expected = PathBuf::from("target")
        .join("x86_64-pc-windows-msvc")
        .join("debug")
        .join("hello.exe");
    assert_eq!(
        default_output_path_for_target(Target::WindowsX86_64, &source),
        expected
    );
    assert_eq!(executable_file_name(Target::LinuxX86_64, "hello"), "hello");
    assert_eq!(
        executable_file_name(Target::WindowsX86_64, "hello"),
        "hello.exe"
    );
}

#[test]
fn nameless_sources_fall_back_to_program() {
    let source = Path::new("..");
    let expected = PathBuf::from("target")
        .join("x86_64-unknown-linux-gnu")
        .join("debug")
        .join("program");
    assert_eq!(default_output_path(source), expected);
    assert_eq!(
        executable_file_name(Target::WindowsX86_64, "program"),
        "program.exe"
    );
}

#[test]
fn mismatched_runtime_is_rejected_with_both_triples() {
    assert!(check_runtime_matches(Target::LinuxX86_64, "x86_64-unknown-linux-gnu").is_ok());
    assert!(check_runtime_matches(Target::WindowsX86_64, "x86_64-pc-windows-msvc").is_ok());

    let error = check_runtime_matches(Target::LinuxX86_64, "x86_64-pc-windows-msvc")
        .expect_err("a Windows runtime must not satisfy a Linux selection");
    assert!(error.contains("mismatch"), "{error}");
    assert!(error.contains("x86_64-unknown-linux-gnu"), "{error}");
    assert!(error.contains("x86_64-pc-windows-msvc"), "{error}");

    let error = check_runtime_matches(Target::LinuxX86_64, "bogus-triple")
        .expect_err("an unrecognised runtime triple must be rejected");
    assert!(error.contains("bogus-triple"), "{error}");
    assert!(error.contains("unsupported"), "{error}");
}

#[test]
fn described_but_not_enabled_targets_fail_the_emission_check() {
    assert!(ensure_native_emission_supported(Target::LinuxX86_64).is_ok());
    let error = ensure_native_emission_supported(Target::WindowsX86_64)
        .expect_err("Windows emission is not enabled yet");
    assert!(error.contains("x86_64-pc-windows-msvc"), "{error}");
    assert!(error.contains("not enabled"), "{error}");
}

#[test]
fn embedded_runtime_reports_and_matches_the_default_on_linux() {
    #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
    {
        assert_eq!(runtime_build_triple(), "x86_64-unknown-linux-gnu");
        assert_eq!(runtime_target(), Ok(Target::LinuxX86_64));
        assert!(check_runtime_matches(DEFAULT_TARGET, runtime_build_triple()).is_ok());
    }
}
