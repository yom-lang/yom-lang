//! Private `std.env` lookup adapter (P5.13 lookup row, ADR-029;
//! interface in `planning/phase-05/alpha4-interfaces.md`). The
//! interpreter dispatches the verified `EnvOp::Get` call to [`get`]
//! over its child-only injected snapshot ([`InjectedEnvironment`]);
//! the host process environment is never read by the interpreter.
//!
//! `env.get(name)` returns `Result[Option[string], EnvError]`: an
//! unset name is absence, a present empty value is `Some("")`, and
//! failures are the closed typed [`EnvLookupError`] set below — no
//! message parsing, sentinel or lossy text conversion crosses this
//! boundary. Empty names and names containing NUL or `=` are
//! `InvalidName`; native values that are not valid text (invalid
//! UTF-8 on Unix, unpaired surrogates on Windows, or an embedded
//! NUL) are `InvalidText`; a failing source is `Io`. Yom strings
//! already exclude NUL, so the NUL checks are defensive for direct
//! adapter callers and injected snapshots.
//!
//! The lookup source is explicit. [`ProcessEnvironment`] delegates
//! to the host process environment via `var_os`, so host name case
//! rules (case-insensitive on Windows, exact on Unix) are the
//! operating system's. [`InjectedEnvironment`] is a child-only
//! snapshot of native `(name, value)` pairs for deterministic
//! injection — including non-Unicode values — without reading or
//! mutating the surrounding process environment.

use std::ffi::{OsStr, OsString};

/// Typed recoverable failures of one environment lookup, mirroring
/// the canonical `EnvError` enum variant-for-variant. Tags are the
/// exact `EnvError` discriminants in reviewed order:
/// `InvalidName` 0, `InvalidText` 1, `Io` 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum EnvLookupError {
    /// Empty name, or a name containing NUL or `=`.
    InvalidName,
    /// The native value is not valid Yom text.
    InvalidText,
    /// The environment source itself failed.
    Io,
}

impl EnvLookupError {
    /// Every variant, in tag order.
    #[allow(dead_code)]
    pub(super) const ALL: [Self; 3] = [Self::InvalidName, Self::InvalidText, Self::Io];

    /// The exact canonical `EnvError` discriminant of this variant.
    pub(super) const fn tag(self) -> u32 {
        match self {
            Self::InvalidName => 0,
            Self::InvalidText => 1,
            Self::Io => 2,
        }
    }

    /// The canonical `EnvError` variant spelling.
    pub(super) const fn variant_name(self) -> &'static str {
        match self {
            Self::InvalidName => "InvalidName",
            Self::InvalidText => "InvalidText",
            Self::Io => "Io",
        }
    }
}

/// A source of native environment entries. Implementations return
/// the raw native value for `name` when present; converting it to
/// text (strictly, never lossily) is [`get`]'s job.
pub(super) trait EnvironmentSource {
    fn lookup(&self, name: &OsStr) -> Result<Option<OsString>, std::io::Error>;
}

/// The host process environment. `var_os` cannot fail, so this
/// source never reports `Io`; name case rules are the host's.
/// Interpreter dispatch never uses it (the injected snapshot is
/// the only source); it remains for adapter tests that pin the
/// host case rules through a child process.
#[allow(dead_code)]
pub(super) struct ProcessEnvironment;

#[allow(dead_code)]
impl EnvironmentSource for ProcessEnvironment {
    fn lookup(&self, name: &OsStr) -> Result<Option<OsString>, std::io::Error> {
        Ok(std::env::var_os(name))
    }
}

/// A child-only environment snapshot injected for one run: ordered
/// native `(name, value)` pairs, consulted in order (first match
/// wins). Unix names are exact; Windows names are case-insensitive.
/// Nothing here reads or mutates the surrounding process
/// environment.
pub(super) struct InjectedEnvironment {
    entries: Vec<(OsString, OsString)>,
}

impl InjectedEnvironment {
    /// Wraps the injected native entries.
    pub(super) fn new(entries: Vec<(OsString, OsString)>) -> Self {
        Self { entries }
    }

    /// An empty child environment: every name is absent.
    #[allow(dead_code)]
    pub(super) const fn empty() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

#[cfg(windows)]
fn same_name(left: &OsStr, right: &OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;

    // Ordinal matching: uppercase individual UTF-16 units without
    // normalization, multi-character expansions or lossy conversion.
    fn upper(unit: u16) -> u16 {
        let Some(ch) = char::from_u32(u32::from(unit)) else {
            return unit;
        };
        let mut chars = ch.to_uppercase();
        match (chars.next(), chars.next()) {
            (Some(one), None) => u16::try_from(one).unwrap_or(unit),
            _ => unit,
        }
    }
    left.encode_wide()
        .map(upper)
        .eq(right.encode_wide().map(upper))
}

#[cfg(not(windows))]
fn same_name(left: &OsStr, right: &OsStr) -> bool {
    left == right
}

impl EnvironmentSource for InjectedEnvironment {
    fn lookup(&self, name: &OsStr) -> Result<Option<OsString>, std::io::Error> {
        for (candidate, value) in &self.entries {
            if same_name(candidate, name) {
                return Ok(Some(value.clone()));
            }
        }
        Ok(None)
    }
}

/// Looks up `name` in `source`.
///
/// The name is validated before the source is consulted: empty
/// names and names containing NUL or `=` are
/// [`EnvLookupError::InvalidName`]. An absent name is `Ok(None)`;
/// a present value — including the empty string — is `Ok(Some(_))`
/// with the native text converted strictly (no replacement
/// characters, no normalization): non-Unicode native data or an
/// embedded NUL is [`EnvLookupError::InvalidText`]. A source
/// failure is [`EnvLookupError::Io`].
pub(super) fn get<S: EnvironmentSource + ?Sized>(
    source: &S,
    name: &str,
) -> Result<Option<String>, EnvLookupError> {
    if name.is_empty() || name.contains('\0') || name.contains('=') {
        return Err(EnvLookupError::InvalidName);
    }
    let raw = source
        .lookup(OsStr::new(name))
        .map_err(|_| EnvLookupError::Io)?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    match raw.to_str() {
        Some(text) if !text.contains('\0') => Ok(Some(text.to_owned())),
        _ => Err(EnvLookupError::InvalidText),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST_CASE_PROBE: &str = "YOM_MIR_ENV_HOST_CASE_PROBE";
    const HOST_CASE_NAME: &str = "YOM_MIR_ENV_HOST_CASE";
    const HOST_CASE_LOWER: &str = "yom_mir_env_host_case";

    /// A source that always fails, to prove validation order and
    /// the `Io` mapping without touching the process environment.
    struct FailingSource;

    impl EnvironmentSource for FailingSource {
        fn lookup(&self, _name: &OsStr) -> Result<Option<OsString>, std::io::Error> {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        }
    }

    fn injected(pairs: &[(&str, &str)]) -> InjectedEnvironment {
        InjectedEnvironment::new(
            pairs
                .iter()
                .map(|(name, value)| (OsString::from(name), OsString::from(value)))
                .collect(),
        )
    }

    /// Native data that is not valid text on this host: invalid
    /// UTF-8 bytes on Unix, an unpaired surrogate on Windows.
    fn invalid_native_text() -> OsString {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![b'a', 0xFF])
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[0x0061, 0xD800])
        }
        #[cfg(not(any(unix, windows)))]
        {
            OsString::from("a\u{0}b")
        }
    }

    #[test]
    fn typed_error_tags_and_names_are_exact() {
        assert_eq!(EnvLookupError::InvalidName.tag(), 0);
        assert_eq!(EnvLookupError::InvalidText.tag(), 1);
        assert_eq!(EnvLookupError::Io.tag(), 2);
        assert_eq!(EnvLookupError::InvalidName.variant_name(), "InvalidName");
        assert_eq!(EnvLookupError::InvalidText.variant_name(), "InvalidText");
        assert_eq!(EnvLookupError::Io.variant_name(), "Io");
        assert_eq!(
            EnvLookupError::ALL,
            [
                EnvLookupError::InvalidName,
                EnvLookupError::InvalidText,
                EnvLookupError::Io
            ]
        );
    }

    #[test]
    fn invalid_names_are_rejected_before_lookup() {
        let source = injected(&[("PATH", "/usr/bin"), ("A", "a"), ("", "empty")]);
        for name in ["", "=", "A=B", "=A", "A=B=C", "A\0B", "\0"] {
            assert_eq!(
                get(&source, name),
                Err(EnvLookupError::InvalidName),
                "name {name:?}"
            );
        }
        // Even a source that would fail reports the name error:
        // validation precedes any lookup.
        assert_eq!(get(&FailingSource, "A=B"), Err(EnvLookupError::InvalidName));
        assert_eq!(
            get(&ProcessEnvironment, ""),
            Err(EnvLookupError::InvalidName)
        );
    }

    #[test]
    fn empty_value_is_present_and_missing_is_absent() {
        let source = injected(&[("YOM_TEST_EMPTY", "")]);
        assert_eq!(
            get(&source, "YOM_TEST_EMPTY"),
            Ok(Some(String::new())),
            "present-but-empty must be Some(\"\")"
        );
        assert_eq!(get(&source, "YOM_TEST_NEVER_SET_7F3A"), Ok(None));
        assert_eq!(
            get(&InjectedEnvironment::empty(), "YOM_TEST_EMPTY"),
            Ok(None)
        );
    }

    #[test]
    fn child_only_environment_never_reads_process_globals() {
        // A name that exists only in the injected child snapshot is
        // found there, while the surrounding process has no such
        // variable before or after the lookup.
        let name = "YOM_MIR_CHILD_ONLY_7F3A9C";
        assert!(std::env::var_os(name).is_none(), "precondition");
        let source = injected(&[(name, "child-value")]);
        assert_eq!(get(&source, name), Ok(Some("child-value".to_owned())));
        assert!(std::env::var_os(name).is_none(), "lookup must not leak");
        // An empty child snapshot reports absence even for names the
        // test-runner process almost certainly carries.
        assert_eq!(get(&InjectedEnvironment::empty(), "PATH"), Ok(None));
    }

    #[test]
    fn injected_snapshot_matches_host_case_and_prefers_first_match() {
        let source = injected(&[("YOM_TEST_CASE", "upper"), ("yom_test_case", "lower")]);
        assert_eq!(get(&source, "YOM_TEST_CASE"), Ok(Some("upper".to_owned())));
        let expected = if cfg!(windows) { "upper" } else { "lower" };
        assert_eq!(get(&source, "yom_test_case"), Ok(Some(expected.to_owned())));
        let source = injected(&[("CAFÉ", "tea"), ("straße", "street")]);
        assert_eq!(get(&source, "STRASSE"), Ok(None));
        assert_eq!(
            get(&source, "café"),
            Ok(cfg!(windows).then(|| "tea".to_owned()))
        );
    }

    #[test]
    fn host_case_follows_the_child_process_environment() {
        // Child probe: spawned by the parent branch below with its
        // own environment, so the test runner's globals are never
        // mutated. Host case rules come from the real `var_os`.
        if get(&ProcessEnvironment, HOST_CASE_PROBE) == Ok(Some("1".to_owned())) {
            assert_eq!(
                get(&ProcessEnvironment, HOST_CASE_NAME),
                Ok(Some("upper".to_owned()))
            );
            #[cfg(windows)]
            assert_eq!(
                get(&ProcessEnvironment, HOST_CASE_LOWER),
                Ok(Some("upper".to_owned())),
                "Windows environment names are case-insensitive"
            );
            #[cfg(not(windows))]
            assert_eq!(
                get(&ProcessEnvironment, HOST_CASE_LOWER),
                Ok(None),
                "non-Windows environment names are case-sensitive"
            );
            return;
        }
        let executable = std::env::current_exe().expect("test executable path");
        let status = std::process::Command::new(executable)
            .env(HOST_CASE_PROBE, "1")
            .env(HOST_CASE_NAME, "upper")
            .arg("host_case_follows_the_child_process_environment")
            .arg("--nocapture")
            .status()
            .expect("spawn child test process");
        assert!(status.success(), "child probe failed: {status}");
    }

    #[test]
    fn valid_native_text_is_returned_exactly() {
        let source = injected(&[("YOM_TEST_TEXT", "a b 雪 --flag")]);
        assert_eq!(
            get(&source, "YOM_TEST_TEXT"),
            Ok(Some("a b 雪 --flag".to_owned()))
        );
    }

    #[test]
    fn invalid_native_value_is_invalid_text() {
        let source = InjectedEnvironment::new(vec![(
            OsString::from("YOM_TEST_NATIVE"),
            invalid_native_text(),
        )]);
        assert_eq!(
            get(&source, "YOM_TEST_NATIVE"),
            Err(EnvLookupError::InvalidText)
        );
        assert_eq!(EnvLookupError::InvalidText.tag(), 1);
    }

    #[test]
    fn nul_in_native_value_is_invalid_text() {
        // Defensive only: Yom strings exclude NUL, but a native
        // snapshot carrying one is rejected, never truncated.
        let source = InjectedEnvironment::new(vec![(
            OsString::from("YOM_TEST_NUL"),
            OsString::from("a\0b"),
        )]);
        assert_eq!(
            get(&source, "YOM_TEST_NUL"),
            Err(EnvLookupError::InvalidText)
        );
    }

    #[test]
    fn source_failure_is_io() {
        assert_eq!(get(&FailingSource, "PATH"), Err(EnvLookupError::Io));
        assert_eq!(EnvLookupError::Io.tag(), 2);
    }

    #[test]
    fn process_environment_reports_absence_without_setting_anything() {
        assert_eq!(
            get(&ProcessEnvironment, "YOM_MIR_PROCESS_ABSENT_7F3A9C"),
            Ok(None)
        );
    }
}
