//! Target descriptor tests: Linux/Windows x64 facts, exact-triple parsing,
//! unknown-target rejection, host-only emission gating (ADR-026), COFF
//! AMD64 object shape on Windows hosts and the Windows-only
//! `yom_runtime_init` wrapper reference.

mod common;

use common::verified_with_sources;
use yom_codegen::{
    CallingConvention, CodegenError, Endianness, EntryPoint, ObjectFormat, Target, TargetError,
    emit_object, emit_object_for_target,
};

fn assert_elf64_x86_64(bytes: &[u8]) {
    assert!(bytes.len() > 64, "object should not be tiny");
    assert_eq!(&bytes[0..4], b"\x7fELF", "ELF magic");
    assert_eq!(bytes[4], 2, "ELFCLASS64");
    assert_eq!(bytes[5], 1, "ELFDATA2LSB");
    assert_eq!(u16::from_le_bytes([bytes[18], bytes[19]]), 62, "EM_X86_64");
}

fn assert_coff64_amd64(bytes: &[u8]) {
    assert!(bytes.len() >= 20, "COFF header should fit");
    // IMAGE_FILE_MACHINE_AMD64 in the COFF file header machine field.
    assert_eq!(
        u16::from_le_bytes([bytes[0], bytes[1]]),
        0x8664,
        "COFF AMD64"
    );
    let sections = u16::from_le_bytes([bytes[2], bytes[3]]);
    // An empty object may carry no sections; the COFF maximum is 96.
    assert!(sections <= 96, "section count {sections}");
    // Relocatable objects carry no optional header.
    assert_eq!(u16::from_le_bytes([bytes[16], bytes[17]]), 0);
    assert_ne!(
        u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        0
    );
}

fn assert_descriptor_format(target: Target, bytes: &[u8]) {
    match target.object_format() {
        ObjectFormat::Elf => assert_elf64_x86_64(bytes),
        ObjectFormat::Coff => assert_coff64_amd64(bytes),
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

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
    // Host-only support (ADR-026) and the host-derived default.
    assert_eq!(
        target.native_emission_supported(),
        Target::host() == Some(target)
    );
    assert_eq!(
        Target::DEFAULT,
        Target::host().unwrap_or(Target::LinuxX86_64)
    );
}

#[test]
fn windows_target_describes_coff_metadata() {
    let target = Target::WindowsX86_64;
    assert_eq!(target.triple(), "x86_64-pc-windows-msvc");
    assert_eq!(target.pointer_bytes(), 8);
    assert_eq!(target.endian(), Endianness::Little);
    assert_eq!(target.calling_convention(), CallingConvention::WindowsX64);
    assert_eq!(target.object_format(), ObjectFormat::Coff);
    assert_eq!(target.object_suffix(), ".obj");
    assert_eq!(target.runtime_archive_suffix(), ".lib");
    assert_eq!(target.executable_suffix(), ".exe");
    assert_eq!(
        target.native_emission_supported(),
        Target::host() == Some(target)
    );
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
fn host_selector_matches_the_compiling_host() {
    // Independent expectation from the standard library's host constants
    // (ARCH/OS) plus cfg for the MSVC/GNU environment axis the constants
    // do not expose. On an unsupported host the CI hosts never produce,
    // both descriptors must be rejected instead (covered below).
    let expected = match (std::env::consts::ARCH, std::env::consts::OS) {
        ("x86_64", "linux") if cfg!(target_env = "gnu") => Some(Target::LinuxX86_64),
        ("x86_64", "windows") if cfg!(target_env = "msvc") => Some(Target::WindowsX86_64),
        _ => None,
    };
    assert_eq!(Target::host(), expected);
    assert_eq!(Target::DEFAULT, expected.unwrap_or(Target::LinuxX86_64));
    for target in Target::ALL {
        assert_eq!(
            target.native_emission_supported(),
            expected == Some(target),
            "{target}"
        );
    }
}

#[test]
fn foreign_targets_are_rejected_before_any_artifact() {
    let (sources, verified) = verified_with_sources("fn main() -> int:\n    return 0\n");
    for target in Target::ALL {
        if Target::host() == Some(target) {
            continue;
        }
        let error = emit_object_for_target(&verified, EntryPoint::Main, &sources, target)
            .expect_err("non-host target emission must be rejected");
        assert!(
            matches!(error, CodegenError::UnsupportedTarget(_)),
            "{target}: {error}"
        );
        let message = error.to_string();
        assert!(message.contains(target.triple()), "{message}");
        assert!(message.contains("not enabled"), "{message}");
        match Target::host() {
            Some(host) => {
                assert!(message.contains(host.triple()), "{message}");
                assert!(message.contains("cross-compilation"), "{message}");
            }
            None => assert!(message.contains("unsupported host"), "{message}"),
        }
    }
}

#[test]
fn host_target_emits_with_the_descriptor_format() {
    let Some(host) = Target::host() else {
        // Unsupported host: emit_object must fail rather than fall back.
        let (sources, verified) = verified_with_sources("fn main() -> int:\n    return 0\n");
        let error = emit_object(&verified, EntryPoint::Main, &sources)
            .expect_err("unsupported host must not emit via the fallback default");
        assert!(matches!(error, CodegenError::UnsupportedTarget(_)));
        return;
    };
    let (sources, verified) = verified_with_sources("fn main() -> int:\n    return 0\n");
    let artifact = emit_object_for_target(&verified, EntryPoint::Main, &sources, host)
        .expect("host target emits");
    assert_descriptor_format(host, &artifact.bytes);
    assert!(contains_bytes(&artifact.bytes, b"yom_fn_main"));
    if host == Target::WindowsX86_64 {
        assert!(
            contains_bytes(&artifact.bytes, b"wmain"),
            "Windows entry must export wmain (ADR-029)"
        );
    } else {
        assert!(
            contains_bytes(&artifact.bytes, b"main"),
            "Linux entry must export main (ADR-029)"
        );
    }
}

#[test]
fn default_entry_point_matches_the_host_target() {
    let (sources, verified) = verified_with_sources("fn main() -> int:\n    return 0\n");
    let Some(host) = Target::host() else {
        assert!(emit_object(&verified, EntryPoint::Main, &sources).is_err());
        return;
    };
    let original = emit_object(&verified, EntryPoint::Main, &sources).expect("default emits");
    let explicit = emit_object_for_target(&verified, EntryPoint::Main, &sources, host)
        .expect("explicit host target emits");
    assert_descriptor_format(host, &explicit.bytes);
    if host == Target::LinuxX86_64 {
        // Byte-identical ELF is the preserved Linux baseline. COFF bytes
        // are not compared across emissions (their header timestamp is
        // not part of the format contract asserted here).
        assert_eq!(explicit.bytes, original.bytes);
        assert_eq!(&explicit.bytes[0..4], b"\x7fELF");
    } else {
        assert_descriptor_format(host, &original.bytes);
    }
}

#[test]
fn windows_wrappers_reference_runtime_init_first_by_construction() {
    if Target::host() != Some(Target::WindowsX86_64) {
        return;
    }
    // Main wrapper.
    let (sources, verified) = verified_with_sources("fn main():\n    print(\"hi\")\n");
    let main_object =
        emit_object_for_target(&verified, EntryPoint::Main, &sources, Target::WindowsX86_64)
            .expect("Windows main object emits");
    assert_coff64_amd64(&main_object.bytes);
    assert!(
        contains_bytes(&main_object.bytes, b"yom_runtime_init"),
        "Windows main wrapper must reference yom_runtime_init"
    );
    // Test wrapper takes the same emit_entry_wrapper path.
    let (sources, verified) = verified_with_sources(concat!(
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "test \"one\":\n",
        "    assert add(1, 2) == 3\n",
    ));
    let test_object = emit_object_for_target(
        &verified,
        EntryPoint::Test(0),
        &sources,
        Target::WindowsX86_64,
    )
    .expect("Windows test object emits");
    assert_coff64_amd64(&test_object.bytes);
    assert!(
        contains_bytes(&test_object.bytes, b"yom_runtime_init"),
        "Windows test wrapper must reference yom_runtime_init"
    );
    // Library objects (no wrapper) declare no init import.
    let library_object =
        emit_object_for_target(&verified, EntryPoint::None, &sources, Target::WindowsX86_64)
            .expect("Windows library object emits");
    assert_coff64_amd64(&library_object.bytes);
    assert!(
        !contains_bytes(&library_object.bytes, b"yom_runtime_init"),
        "EntryPoint::None must not reference yom_runtime_init"
    );
}

#[test]
fn linux_objects_never_reference_runtime_init() {
    if Target::host() != Some(Target::LinuxX86_64) {
        return;
    }
    let (sources, verified) = verified_with_sources(concat!(
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "test \"one\":\n",
        "    assert add(1, 2) == 3\n",
        "fn main():\n",
        "    print(add(1, 2))\n",
    ));
    for entry in [EntryPoint::Main, EntryPoint::Test(0), EntryPoint::None] {
        let artifact = emit_object_for_target(&verified, entry, &sources, Target::LinuxX86_64)
            .expect("Linux object emits");
        assert_elf64_x86_64(&artifact.bytes);
        assert!(
            !contains_bytes(&artifact.bytes, b"yom_runtime_init"),
            "Linux objects must not reference yom_runtime_init ({entry:?})"
        );
    }
}
