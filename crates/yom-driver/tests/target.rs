//! Driver target-selection tests: host-derived default behaviour, Windows
//! naming metadata, and rejection of a mismatched runtime before linking.

use std::path::{Path, PathBuf};

use yom_driver::target::{
    DEFAULT_TARGET, Target, check_runtime_matches, default_output_path,
    default_output_path_for_target, ensure_native_emission_supported, executable_file_name,
    parse_target, runtime_build_triple, runtime_target,
};

#[test]
fn parse_target_accepts_exactly_the_described_triples() {
    assert_eq!(
        parse_target("x86_64-unknown-linux-gnu"),
        Ok(Target::LinuxX86_64)
    );
    assert_eq!(
        parse_target("x86_64-pc-windows-msvc"),
        Ok(Target::WindowsX86_64)
    );
    assert!(parse_target("aarch64-unknown-linux-gnu").is_err());
    assert!(parse_target("x86_64-pc-windows-gnu").is_err());
    assert!(parse_target("").is_err());
}

#[test]
fn default_target_is_derived_from_the_actual_host() {
    #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
    assert_eq!(DEFAULT_TARGET, Target::LinuxX86_64);
    #[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
    assert_eq!(DEFAULT_TARGET, Target::WindowsX86_64);
    #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
    assert_eq!(DEFAULT_TARGET.triple(), "x86_64-unknown-linux-gnu");
    #[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
    assert_eq!(DEFAULT_TARGET.triple(), "x86_64-pc-windows-msvc");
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
fn linux_output_path_keeps_the_linux_layout() {
    let source = Path::new("examples").join("hello.yom");
    let expected = PathBuf::from("target")
        .join("x86_64-unknown-linux-gnu")
        .join("debug")
        .join("hello");
    assert_eq!(
        default_output_path_for_target(Target::LinuxX86_64, &source),
        expected
    );
    #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
    assert_eq!(default_output_path(&source), expected);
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
    #[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
    assert_eq!(default_output_path(&source), expected);
    assert_eq!(executable_file_name(Target::LinuxX86_64, "hello"), "hello");
    assert_eq!(
        executable_file_name(Target::WindowsX86_64, "hello"),
        "hello.exe"
    );
}

#[test]
fn nameless_sources_fall_back_to_program() {
    let source = Path::new("..");
    let linux_expected = PathBuf::from("target")
        .join("x86_64-unknown-linux-gnu")
        .join("debug")
        .join("program");
    assert_eq!(
        default_output_path_for_target(Target::LinuxX86_64, source),
        linux_expected
    );
    #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
    assert_eq!(default_output_path(source), linux_expected);
    let windows_expected = PathBuf::from("target")
        .join("x86_64-pc-windows-msvc")
        .join("debug")
        .join("program.exe");
    assert_eq!(
        default_output_path_for_target(Target::WindowsX86_64, source),
        windows_expected
    );
    #[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
    assert_eq!(default_output_path(source), windows_expected);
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

    let error = check_runtime_matches(Target::WindowsX86_64, "x86_64-unknown-linux-gnu")
        .expect_err("a Linux runtime must not satisfy a Windows selection");
    assert!(error.contains("mismatch"), "{error}");
    assert!(error.contains("x86_64-pc-windows-msvc"), "{error}");
    assert!(error.contains("x86_64-unknown-linux-gnu"), "{error}");

    let error = check_runtime_matches(Target::LinuxX86_64, "bogus-triple")
        .expect_err("an unrecognised runtime triple must be rejected");
    assert!(error.contains("bogus-triple"), "{error}");
    assert!(error.contains("unsupported"), "{error}");
}

#[test]
fn only_the_host_target_passes_the_emission_check() {
    #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
    {
        assert!(ensure_native_emission_supported(Target::LinuxX86_64).is_ok());
        assert!(ensure_native_emission_supported(DEFAULT_TARGET).is_ok());
        let error = ensure_native_emission_supported(Target::WindowsX86_64)
            .expect_err("a foreign Windows selection must not emit on a Linux host");
        assert!(error.contains("x86_64-pc-windows-msvc"), "{error}");
        assert!(error.contains("not enabled"), "{error}");
    }
    #[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
    {
        assert!(ensure_native_emission_supported(Target::WindowsX86_64).is_ok());
        assert!(ensure_native_emission_supported(DEFAULT_TARGET).is_ok());
        let error = ensure_native_emission_supported(Target::LinuxX86_64)
            .expect_err("a foreign Linux selection must not emit on a Windows host");
        assert!(error.contains("x86_64-unknown-linux-gnu"), "{error}");
        assert!(error.contains("not enabled"), "{error}");
    }
}

#[test]
fn embedded_runtime_reports_and_matches_the_default_on_this_host() {
    #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
    {
        assert_eq!(runtime_build_triple(), "x86_64-unknown-linux-gnu");
        assert_eq!(runtime_target(), Ok(Target::LinuxX86_64));
        assert!(check_runtime_matches(DEFAULT_TARGET, runtime_build_triple()).is_ok());
    }
    #[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
    {
        assert_eq!(runtime_build_triple(), "x86_64-pc-windows-msvc");
        assert_eq!(runtime_target(), Ok(Target::WindowsX86_64));
        assert!(check_runtime_matches(DEFAULT_TARGET, runtime_build_triple()).is_ok());
    }
}
