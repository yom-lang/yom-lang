//! Target descriptor tests: Linux/Windows x64 facts, exact-triple parsing,
//! unknown-target rejection and described-but-not-emittable Windows metadata.

mod common;

use common::verified_with_sources;
use yom_codegen::{
    CallingConvention, CodegenError, Endianness, EntryPoint, ObjectFormat, Target, TargetError,
    emit_object, emit_object_for_target,
};

#[test]
fn linux_target_describes_the_preserved_baseline() {
    let target = Target::LinuxX86_64;
    assert_eq!(target.triple(), "x86_64-unknown-linux-gnu");
    assert_eq!(target.pointer_bytes(), 8);
    assert_eq!(target.endian(), Endianness::Little);
    assert_eq!(target.calling_convention(), CallingConvention::SystemV);
    assert_eq!(target.object_format(), ObjectFormat::Elf);
    assert_eq!(target.object_suffix(), ".o");
    assert_eq!(target.runtime_archive_suffix(), ".a");
    assert_eq!(target.executable_suffix(), "");
    assert!(target.native_emission_supported());
    assert_eq!(Target::DEFAULT, target);
}

#[test]
fn windows_target_describes_metadata_without_enabling_emission() {
    let target = Target::WindowsX86_64;
    assert_eq!(target.triple(), "x86_64-pc-windows-msvc");
    assert_eq!(target.pointer_bytes(), 8);
    assert_eq!(target.endian(), Endianness::Little);
    assert_eq!(target.calling_convention(), CallingConvention::WindowsX64);
    assert_eq!(target.object_format(), ObjectFormat::Coff);
    assert_eq!(target.object_suffix(), ".obj");
    assert_eq!(target.runtime_archive_suffix(), ".lib");
    assert_eq!(target.executable_suffix(), ".exe");
    assert!(!target.native_emission_supported());
}

#[test]
fn every_described_target_round_trips_through_its_triple() {
    assert_eq!(Target::ALL, [Target::LinuxX86_64, Target::WindowsX86_64]);
    for target in Target::ALL {
        assert_eq!(Target::parse(target.triple()), Ok(target));
        assert_eq!(target.triple().parse::<Target>(), Ok(target));
        assert_eq!(target.to_string(), target.triple());
    }
}

#[test]
fn unknown_targets_are_rejected_exactly() {
    for triple in [
        "",
        "x86_64",
        "aarch64-unknown-linux-gnu",
        "x86_64-pc-windows-gnu",
        "x86_64-unknown-linux-musl",
        "X86_64-UNKNOWN-LINUX-GNU",
        "x86_64-unknown-linux-gnu ",
        " x86_64-unknown-linux-gnu",
        "x86_64-unknown-linux-gnu\0",
    ] {
        let error = Target::parse(triple).expect_err("unknown triple must be rejected");
        assert_eq!(error, TargetError::UnknownTarget(triple.to_owned()));
        assert!(error.to_string().contains("unknown target"), "{error}");
    }
}

#[test]
fn windows_emission_is_rejected_before_any_artifact() {
    let (sources, verified) = verified_with_sources("fn main() -> int:\n    return 0\n");
    let error =
        emit_object_for_target(&verified, EntryPoint::Main, &sources, Target::WindowsX86_64)
            .expect_err("Windows emission is described but not enabled");
    assert!(matches!(error, CodegenError::UnsupportedTarget(_)));
    let message = error.to_string();
    assert!(message.contains("x86_64-pc-windows-msvc"), "{message}");
    assert!(message.contains("not enabled"), "{message}");
}

#[test]
fn explicit_linux_target_matches_the_original_emit_object_entry_point() {
    let (sources, verified) = verified_with_sources("fn main() -> int:\n    return 0\n");
    let original =
        emit_object(&verified, EntryPoint::Main, &sources).expect("default target emits");
    let explicit =
        emit_object_for_target(&verified, EntryPoint::Main, &sources, Target::LinuxX86_64)
            .expect("explicit Linux target emits");
    assert_eq!(explicit.bytes, original.bytes);
    assert_eq!(&explicit.bytes[0..4], b"\x7fELF");
    assert_eq!(explicit.bytes[4], 2, "ELFCLASS64");
    assert_eq!(
        u16::from_le_bytes([explicit.bytes[18], explicit.bytes[19]]),
        62
    );
}
