//! Runtime build-target reporting: the embedded archive must tell the driver
//! which triple it was built for.

#[test]
fn build_target_triple_matches_the_build() {
    assert_eq!(
        yom_runtime::target::build_target_triple(),
        yom_runtime::target::BUILD_TARGET_TRIPLE
    );
    assert!(
        !yom_runtime::target::build_target_triple().is_empty(),
        "build triple is recorded by build.rs"
    );
}

#[test]
fn linux_gnu_build_reports_the_linux_target() {
    #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
    assert_eq!(
        yom_runtime::target::build_target_triple(),
        "x86_64-unknown-linux-gnu"
    );
}

#[test]
fn windows_msvc_build_reports_the_windows_target() {
    #[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
    assert_eq!(
        yom_runtime::target::build_target_triple(),
        "x86_64-pc-windows-msvc"
    );
}
