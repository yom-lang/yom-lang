//! Strict `native.json` descriptor validation for local native
//! packages (ADR-034, ADR-035, ADR-036).
//!
//! Schema 1 is fixture-private: it defines exactly the fields below
//! (plus the optional `system_libraries` array of ADR-035) and nothing
//! else. Parsing rejects duplicate keys at every level through a
//! custom visitor, so serde's default last-value-wins object handling
//! cannot hide a repeated field. Validation never executes provider
//! code or package scripts; it only reads the descriptor and the
//! artifact bytes to check the recorded SHA-256. Every failure is a
//! field-specific `String` error that the loader reports as `E2024`
//! at the importer's `import` span.

pub(crate) mod schema4;
pub(crate) mod structured;

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use sha2::{Digest, Sha256};
use yom_source::{SourceId, SourceMap, SourceSpan};

/// The one reviewed export profile of schema 1 (ADR-034):
/// `fn(string) -> Result[int, int]` borrowed for the call.
pub(crate) const NATIVE_PROFILE: &str = "borrowed_bytes_to_int_v1";

/// Maximum number of host system libraries one native package may
/// declare in `system_libraries` (ADR-035).
pub(crate) const MAX_SYSTEM_LIBRARIES: usize = 64;

/// Whether `name` is a valid host system library name:
/// `^[A-Za-z][A-Za-z0-9_]*$` (ADR-035). The name is never accepted
/// as a path, flag or linker option; the platform spelling (`<name>.lib`
/// on Windows, `-l<name>` on Linux) is added exactly by the linker.
pub(crate) fn is_valid_system_library_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// The checked physical form of one native artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeArtifactKind {
    /// A single relocatable object (`.obj`/`.o`).
    Object,
    /// A static library archive (`.lib`/`.a`).
    Staticlib,
}

/// One validated native export: its Yom name, exact C symbol, and
/// compiler-private virtual symbol span.
#[derive(Clone, Debug)]
pub(crate) struct NativeExport {
    pub structured: Option<std::sync::Arc<structured::Output>>,
    pub operation: yom_hir::OperationId,
    pub input_names: Vec<String>,
    pub symbol: String,
    pub signature: yom_mir::ForeignSignature,
    /// Yom export name (`[a-z][a-z0-9_]*`).
    pub name: String,
    /// Virtual source span whose text is exactly the C symbol.
    pub symbol_span: SourceSpan,
}

/// One validated native package: descriptor facts plus the virtual
/// export spans minted for codegen.
#[derive(Clone, Debug)]
pub(crate) struct NativePackage {
    pub declarations: Option<std::sync::Arc<NativeDeclarations>>,
    /// Package name (equal to `[package] name`).
    pub package: String,
    /// Strictly resolved artifact file inside the package root.
    pub artifact_file: PathBuf,
    /// Recorded (and verified) artifact SHA-256, lowercase hex.
    pub artifact_sha256: String,
    /// SDK plan digest, absent on legacy packages.
    pub plan_digest: Option<String>,
    /// Physical artifact kind for linker staging.
    pub artifact_kind: NativeArtifactKind,
    /// Declared host system libraries in descriptor order (ADR-035).
    pub system_libraries: Vec<String>,
    /// Exports in sorted public-name order.
    pub exports: Vec<NativeExport>,
}

#[derive(Debug)]
pub(crate) struct NativeDeclarations {
    pub module: yom_parser::yom_ast::Module,
    pub resolution: yom_resolve::Resolution,
}

/// One immutable normalized operation plan for a validated
/// export: its exact Yom name, C symbol, and ordered validated
/// ABI signature (including owned capacity for schema 3). Plans
/// are built pure and deterministically from the raw descriptor
/// alone — no filesystem, source spans, or `SourceMap` — and
/// virtual sources are minted from them only after every plan
/// has been built successfully.
#[derive(Clone, Debug, PartialEq, Eq)]
struct NativePlan {
    name: String,
    symbol: String,
    signature: yom_mir::ForeignSignature,
}

/// One linker input an analysis must supply for a native package:
/// the exact artifact bytes location, digest, and kind.
#[derive(Clone, Debug)]
pub(crate) struct NativeLinkInput {
    /// Package name.
    pub package: String,
    /// Resolved artifact path.
    pub path: PathBuf,
    /// Expected SHA-256, lowercase hex.
    pub sha256: String,
    /// Rechecked against the digest-verified bytes at staging.
    pub plan_digest: Option<String>,
    /// Physical artifact kind.
    pub kind: NativeArtifactKind,
    /// Declared host system libraries in descriptor order (ADR-035).
    pub system_libraries: Vec<String>,
}

/// Computes the lowercase hex SHA-256 digest of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// The raw descriptor document, before cross-field validation.
#[derive(Debug)]
struct RawDescriptor {
    schema: serde_json::Value,
    package: serde_json::Value,
    abi_major: serde_json::Value,
    target: serde_json::Value,
    artifact: RawArtifact,
    system_libraries: SystemLibraries,
    exports: Exports,
}

#[derive(Debug)]
struct RawArtifact {
    path: serde_json::Value,
    sha256: serde_json::Value,
}

#[derive(Debug)]
struct RawExport {
    symbol: serde_json::Value,
    profile: serde_json::Value,
    result: Option<serde_json::Value>,
    capacity: Option<serde_json::Value>,
}

fn json_type_name(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

fn expect_integer(value: &serde_json::Value, field: &str) -> Result<i64, String> {
    match value {
        serde_json::Value::Number(number) => number.as_i64().ok_or_else(|| {
            format!(
                "field `{field}` must be an integer, found {}",
                json_type_name(value)
            )
        }),
        _ => Err(format!(
            "field `{field}` must be an integer, found {}",
            json_type_name(value)
        )),
    }
}

fn expect_string<'a>(value: &'a serde_json::Value, field: &str) -> Result<&'a str, String> {
    value.as_str().ok_or_else(|| {
        format!(
            "field `{field}` must be a string, found {}",
            json_type_name(value)
        )
    })
}

fn is_ascii_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|character| {
        character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
    })
}

/// Frozen normative Yom hard keywords (names.md section 2.2). This
/// list is deliberately not derived from the local lexer alone, so
/// the rejection applies identically on pre-merge branches; the
/// driver tests check lexer parity against the shared corpus.
const YOM_KEYWORDS: &[&str] = &[
    "import",
    "pub",
    "fn",
    "test",
    "let",
    "var",
    "return",
    "assert",
    "if",
    "else",
    "while",
    "break",
    "continue",
    "and",
    "or",
    "not",
    "true",
    "false",
    "requires",
    "ensures",
    "invariant",
    "old",
    "struct",
    "enum",
    "mut",
    "self",
    "match",
    "case",
    "trait",
    "impl",
    "extends",
];

/// C provider keywords (names.md section 5).
const C_PROVIDER_KEYWORDS: &[&str] = &[
    "auto", "break", "case", "char", "const", "continue", "default", "do", "double", "else",
    "enum", "extern", "float", "for", "goto", "if", "inline", "int", "long", "register",
    "restrict", "return", "short", "signed", "sizeof", "static", "struct", "switch", "typedef",
    "union", "unsigned", "void", "volatile", "while",
];

/// Rust provider keywords, including reserved-for-future words and
/// `main` (names.md section 5).
const RUST_PROVIDER_KEYWORDS: &[&str] = &[
    "as", "async", "await", "crate", "dyn", "false", "fn", "impl", "in", "let", "loop", "match",
    "mod", "move", "mut", "pub", "ref", "self", "super", "trait", "true", "type", "unsafe", "use",
    "where", "abstract", "become", "box", "final", "macro", "override", "priv", "typeof",
    "unsized", "virtual", "yield", "try", "main",
];

/// Stdint typedef names that the pattern below does not spell out.
const RESERVED_TYPEDEF_NAMES: &[&str] = &["intptr_t", "uintptr_t", "intmax_t", "uintmax_t"];

fn is_reserved_typedef(name: &str) -> bool {
    if RESERVED_TYPEDEF_NAMES.contains(&name) {
        return true;
    }
    let rest = name.strip_prefix('u').unwrap_or(name);
    let Some(mut rest) = rest.strip_prefix("int") else {
        return false;
    };
    for prefix in ["_fast", "_least"] {
        if let Some(stripped) = rest.strip_prefix(prefix) {
            rest = stripped;
            break;
        }
    }
    let digits = rest
        .bytes()
        .take_while(|&byte| byte.is_ascii_digit())
        .count();
    digits > 0 && &rest[digits..] == "_t"
}

/// The first callable-name rejection for `name`, in the fixed
/// precedence order shared with the SDK generator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CallableNameRejection {
    InvalidShape,
    YomKeyword,
    ReservedPrefix,
    ReservedTypedef,
    CProviderKeyword,
    RustProviderKeyword,
}

fn callable_name_rejection(name: &str) -> Option<CallableNameRejection> {
    if !is_ascii_identifier(name) {
        return Some(CallableNameRejection::InvalidShape);
    }
    if YOM_KEYWORDS.contains(&name) {
        return Some(CallableNameRejection::YomKeyword);
    }
    if name.starts_with("yni_") || name.starts_with("yni3_") || name.starts_with("yom_") {
        return Some(CallableNameRejection::ReservedPrefix);
    }
    if is_reserved_typedef(name) {
        return Some(CallableNameRejection::ReservedTypedef);
    }
    if C_PROVIDER_KEYWORDS.contains(&name) {
        return Some(CallableNameRejection::CProviderKeyword);
    }
    if RUST_PROVIDER_KEYWORDS.contains(&name) {
        return Some(CallableNameRejection::RustProviderKeyword);
    }
    None
}

fn check_callable_name(field: &str, name: &str, noun: &str) -> Result<(), String> {
    let Some(rejection) = callable_name_rejection(name) else {
        return Ok(());
    };
    Err(match rejection {
        CallableNameRejection::InvalidShape => format!(
            "field `{field}` `{name}` is not a valid {noun} name \
             (invalid name shape: [a-z][a-z0-9_]*)"
        ),
        CallableNameRejection::YomKeyword => format!(
            "field `{field}`: {noun} `{name}` is not a callable Yom name \
             (Yom keyword `{name}`); publish a new descriptor with a renamed {noun}, \
             a regenerated provider symbol and provider function; no alias was created"
        ),
        CallableNameRejection::ReservedPrefix => {
            format!("field `{field}` `{name}` uses a reserved prefix (yni_, yni3_, yom_)")
        }
        CallableNameRejection::ReservedTypedef => format!(
            "field `{field}` `{name}` is a reserved typedef name \
             (u?int(_fast|_least)?[0-9]+_t, intptr_t, uintptr_t, intmax_t or uintmax_t)"
        ),
        CallableNameRejection::CProviderKeyword => {
            format!("field `{field}` `{name}` is a C provider keyword")
        }
        CallableNameRejection::RustProviderKeyword => {
            format!("field `{field}` `{name}` is a Rust provider keyword")
        }
    })
}

fn is_valid_symbol(text: &str) -> bool {
    let Some(middle) = text
        .strip_prefix("yom_")
        .and_then(|rest| rest.strip_suffix("_v1_count"))
    else {
        return false;
    };
    is_ascii_identifier(middle)
}

fn is_lower_hex_digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Validates the descriptor-relative artifact path spelling and
/// resolves it strictly inside `package_root`.
fn resolve_artifact_path(
    package_root: &Path,
    relative: &str,
) -> Result<(PathBuf, NativeArtifactKind), String> {
    // Reject Windows drive-prefixed, rooted and prefix spellings on
    // every host (even when compiled on Linux): an ASCII letter
    // followed by `:` anywhere in the path spelling, a leading `/`,
    // or any `:` inside a component is never a portable relative
    // package path.
    let bytes = relative.as_bytes();
    let drive_prefixed = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if relative.is_empty()
        || relative.contains('\\')
        || relative.starts_with('/')
        || drive_prefixed
        || relative.split('/').any(|part| part.contains(':'))
    {
        return Err(format!(
            "field `artifact.path` must be a relative /-separated path, got {relative:?}"
        ));
    }
    // Component-level checks through the host parser as well:
    // prefix/root/parent/current components are all forbidden.
    if Path::new(relative).components().any(|component| {
        matches!(
            component,
            std::path::Component::Prefix(_)
                | std::path::Component::RootDir
                | std::path::Component::ParentDir
                | std::path::Component::CurDir
        )
    }) {
        return Err(format!(
            "field `artifact.path` must not contain prefix, root, `.` or `..` components, got {relative:?}"
        ));
    }
    let mut components = relative.split('/');
    if components.any(|part| part.is_empty() || part == "." || part == "..") {
        return Err(format!(
            "field `artifact.path` must not contain empty, `.` or `..` components, got {relative:?}"
        ));
    }
    let file_name = relative.rsplit('/').next().unwrap_or_default();
    let kind = if file_name.ends_with(".obj") || file_name.ends_with(".o") {
        NativeArtifactKind::Object
    } else if file_name.ends_with(".lib") || file_name.ends_with(".a") {
        NativeArtifactKind::Staticlib
    } else {
        return Err(format!(
            "field `artifact.path` must name a .obj/.o object or .lib/.a static library, got {relative:?}"
        ));
    };
    let candidate = package_root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
    let resolved = candidate
        .canonicalize()
        .map_err(|error| format!("field `artifact.path` cannot be resolved: {error}"))?;
    let root = package_root
        .canonicalize()
        .map_err(|error| format!("package root cannot be resolved: {error}"))?;
    if !resolved.starts_with(&root) {
        return Err("field `artifact.path` escapes the package directory".to_owned());
    }
    if !resolved.is_file() {
        return Err("field `artifact.path` is not a regular file".to_owned());
    }
    Ok((resolved, kind))
}

impl<'de> Deserialize<'de> for RawDescriptor {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct RawVisitor;

        impl<'de> Visitor<'de> for RawVisitor {
            type Value = RawDescriptor;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("native descriptor object")
            }

            fn visit_map<A>(self, mut access: A) -> Result<RawDescriptor, A::Error>
            where
                A: MapAccess<'de>,
            {
                const REQUIRED: &[&str] = &[
                    "schema",
                    "package",
                    "abi_major",
                    "target",
                    "artifact",
                    "exports",
                ];
                let mut seen: Vec<String> = Vec::new();
                let mut schema = None;
                let mut package = None;
                let mut abi_major = None;
                let mut target = None;
                let mut artifact = None;
                let mut exports = None;
                let mut system_libraries = None;
                while let Some(key) = access.next_key::<String>()? {
                    if seen.contains(&key) {
                        return Err(de::Error::custom(format!(
                            "duplicate key `{key}` in native descriptor object"
                        )));
                    }
                    seen.push(key.clone());
                    match key.as_str() {
                        "schema" => schema = Some(access.next_value()?),
                        "package" => package = Some(access.next_value()?),
                        "abi_major" => abi_major = Some(access.next_value()?),
                        "target" => target = Some(access.next_value()?),
                        "artifact" => artifact = Some(access.next_value()?),
                        "system_libraries" => system_libraries = Some(access.next_value()?),
                        "exports" => exports = Some(access.next_value()?),
                        other => {
                            return Err(de::Error::custom(format!(
                                "field `{other}` is unknown in native descriptor object"
                            )));
                        }
                    }
                }
                for key in REQUIRED {
                    if !seen.iter().any(|seen_key| seen_key == key) {
                        return Err(de::Error::custom(format!(
                            "field `{key}` is missing in native descriptor object"
                        )));
                    }
                }
                Ok(RawDescriptor {
                    schema: schema.expect("checked above"),
                    package: package.expect("checked above"),
                    abi_major: abi_major.expect("checked above"),
                    target: target.expect("checked above"),
                    artifact: artifact.expect("checked above"),
                    system_libraries: system_libraries.unwrap_or(SystemLibraries(Vec::new())),
                    exports: exports.expect("checked above"),
                })
            }
        }

        deserializer.deserialize_map(RawVisitor)
    }
}

impl<'de> Deserialize<'de> for RawArtifact {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct RawVisitor;

        impl<'de> Visitor<'de> for RawVisitor {
            type Value = RawArtifact;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("native artifact object")
            }

            fn visit_map<A>(self, mut access: A) -> Result<RawArtifact, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut seen: Vec<String> = Vec::new();
                let mut path = None;
                let mut sha256 = None;
                while let Some(key) = access.next_key::<String>()? {
                    if seen.contains(&key) {
                        return Err(de::Error::custom(format!(
                            "duplicate key `{key}` in artifact object"
                        )));
                    }
                    seen.push(key.clone());
                    match key.as_str() {
                        "path" => path = Some(access.next_value()?),
                        "sha256" => sha256 = Some(access.next_value()?),
                        other => {
                            return Err(de::Error::custom(format!(
                                "field `artifact.{other}` is unknown"
                            )));
                        }
                    }
                }
                for key in ["path", "sha256"] {
                    if !seen.iter().any(|seen_key| seen_key == key) {
                        return Err(de::Error::custom(format!(
                            "field `artifact.{key}` is missing"
                        )));
                    }
                }
                Ok(RawArtifact {
                    path: path.expect("checked above"),
                    sha256: sha256.expect("checked above"),
                })
            }
        }

        deserializer.deserialize_map(RawVisitor)
    }
}

impl<'de> Deserialize<'de> for RawExport {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct RawVisitor;

        impl<'de> Visitor<'de> for RawVisitor {
            type Value = RawExport;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("native export object")
            }

            fn visit_map<A>(self, mut access: A) -> Result<RawExport, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut seen: Vec<String> = Vec::new();
                let mut symbol = None;
                let mut profile = None;
                let mut result = None;
                let mut capacity = None;
                while let Some(key) = access.next_key::<String>()? {
                    if seen.contains(&key) {
                        return Err(de::Error::custom(format!(
                            "duplicate key `{key}` in export object"
                        )));
                    }
                    seen.push(key.clone());
                    match key.as_str() {
                        "symbol" => symbol = Some(access.next_value()?),
                        "profile" => profile = Some(access.next_value()?),
                        "result" => result = Some(access.next_value()?),
                        "capacity" => capacity = Some(access.next_value()?),
                        other => {
                            return Err(de::Error::custom(format!(
                                "field `exports.<name>.{other}` is unknown"
                            )));
                        }
                    }
                }
                for key in ["symbol", "profile"] {
                    if !seen.iter().any(|seen_key| seen_key == key) {
                        return Err(de::Error::custom(format!(
                            "field `exports.<name>.{key}` is missing"
                        )));
                    }
                }
                Ok(RawExport {
                    symbol: symbol.expect("checked above"),
                    profile: profile.expect("checked above"),
                    result,
                    capacity,
                })
            }
        }

        deserializer.deserialize_map(RawVisitor)
    }
}

/// Strictly parses the duplicate-rejecting exports object: duplicate
/// export keys are reported with the exports field, never merged.
fn deserialize_exports<'de, D>(deserializer: D) -> Result<Vec<(String, RawExport)>, D::Error>
where
    D: Deserializer<'de>,
{
    struct ExportsVisitor;

    impl<'de> Visitor<'de> for ExportsVisitor {
        type Value = Vec<(String, RawExport)>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("native exports object")
        }

        fn visit_map<A>(self, mut access: A) -> Result<Vec<(String, RawExport)>, A::Error>
        where
            A: MapAccess<'de>,
        {
            let mut entries: Vec<(String, RawExport)> = Vec::new();
            while let Some(key) = access.next_key::<String>()? {
                if entries.iter().any(|(seen, _)| seen == &key) {
                    return Err(de::Error::custom(format!(
                        "duplicate key `{key}` in exports object"
                    )));
                }
                let value = access.next_value()?;
                entries.push((key, value));
            }
            Ok(entries)
        }
    }

    deserializer.deserialize_map(ExportsVisitor)
}

/// The duplicate-rejecting exports object as a serde value.
#[derive(Debug)]
struct Exports(Vec<(String, RawExport)>);

impl<'de> Deserialize<'de> for Exports {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserialize_exports(deserializer).map(Exports)
    }
}

/// The optional duplicate-rejecting `system_libraries` array (ADR-035).
/// Absent means no system libraries.
#[derive(Debug)]
struct SystemLibraries(Vec<String>);

impl<'de> Deserialize<'de> for SystemLibraries {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct SystemLibrariesVisitor;

        impl<'de> Visitor<'de> for SystemLibrariesVisitor {
            type Value = SystemLibraries;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("field `system_libraries` JSON array of strings")
            }

            fn visit_seq<A>(self, mut access: A) -> Result<SystemLibraries, A::Error>
            where
                A: de::SeqAccess<'de>,
            {
                let mut names: Vec<String> = Vec::new();
                while let Some(value) = access.next_element::<serde_json::Value>()? {
                    let name = match value {
                        serde_json::Value::String(name) => name,
                        other => {
                            return Err(de::Error::custom(format!(
                                "field `system_libraries` entries must be strings, found {}",
                                json_type_name(&other)
                            )));
                        }
                    };
                    if names.len() >= MAX_SYSTEM_LIBRARIES {
                        return Err(de::Error::custom(format!(
                            "field `system_libraries` must contain at most \
                             {MAX_SYSTEM_LIBRARIES} entries"
                        )));
                    }
                    if !is_valid_system_library_name(&name) {
                        return Err(de::Error::custom(format!(
                            "field `system_libraries` contains invalid library name {name:?}: \
                             must match ^[A-Za-z][A-Za-z0-9_]*$"
                        )));
                    }
                    if names.contains(&name) {
                        return Err(de::Error::custom(format!(
                            "field `system_libraries` contains duplicate library name `{name}`"
                        )));
                    }
                    names.push(name);
                }
                Ok(SystemLibraries(names))
            }
        }

        deserializer.deserialize_seq(SystemLibrariesVisitor)
    }
}

/// Parses `text` as a strict native descriptor document without
/// cross-field validation. Duplicate keys at any level and
/// non-JSON constants are rejected with field-specific messages.
fn parse_descriptor(text: &str) -> Result<RawDescriptor, String> {
    let mut stream = serde_json::Deserializer::from_str(text);
    let raw = RawDescriptor::deserialize(&mut stream)
        .map_err(|error| format!("invalid native descriptor JSON: {error}"))?;
    stream
        .end()
        .map_err(|error| format!("invalid native descriptor JSON: {error}"))?;
    Ok(raw)
}

/// Builds the normalized plan for one export, applying the exact
/// per-export checks and error order the validator has always
/// used, without touching any `SourceMap`.
fn build_native_plan(
    schema: i64,
    package: &str,
    name: &str,
    export: &RawExport,
) -> Result<NativePlan, String> {
    check_callable_name(&format!("exports.{name}"), name, "export")?;
    let symbol = expect_string(&export.symbol, &format!("exports.{name}.symbol"))?;
    if schema != 3 && (export.result.is_some() || export.capacity.is_some()) {
        return Err(format!(
            "exports.{name}: result and capacity require schema 3"
        ));
    }
    let signature = if schema == 1 {
        if !is_valid_symbol(symbol) {
            return Err(format!(
                "field `exports.{name}.symbol` must match yom_[a-z][a-z0-9_]*_v1_count, got `{symbol}`"
            ));
        }
        if expect_string(&export.profile, &format!("exports.{name}.profile"))? != NATIVE_PROFILE {
            return Err(format!(
                "field `exports.{name}.profile` must be exactly `{NATIVE_PROFILE}`"
            ));
        }
        yom_mir::ForeignSignature::LegacyCount
    } else {
        let prefix = if schema == 3 { "yni3" } else { "yni" };
        let expected = format!("{prefix}_{package}_v1_{name}");
        if !is_ascii_identifier(package) || symbol != expected {
            return Err(format!(
                "field `exports.{name}.symbol` requires a lowercase package and `{expected}`"
            ));
        }
        let invalid =
            || format!("field `exports.{name}.profile` requires 1–4 supported parameters");
        let values = export
            .profile
            .as_array()
            .filter(|v| v.len() <= yom_mir::ForeignSignature::MAX_PARAMS)
            .ok_or_else(invalid)?;
        let params = values
            .iter()
            .map(|value| match value.as_str() {
                Some("int") => Ok(yom_types::Primitive::Int),
                Some("string") => Ok(yom_types::Primitive::String),
                Some("buffer") if schema == 3 => Ok(yom_types::Primitive::Buffer),
                _ => Err(invalid()),
            })
            .collect::<Result<Vec<_>, _>>()?;
        if schema == 3 {
            let result = match export.result.as_ref().and_then(|v| v.as_str()) {
                Some("string") => yom_types::Primitive::String,
                Some("buffer") => yom_types::Primitive::Buffer,
                _ => return Err(format!("exports.{name}.result requires string or buffer")),
            };
            let capacity = export
                .capacity
                .as_ref()
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(0);
            yom_mir::ForeignSignature::owned(&params, result, capacity).ok_or_else(|| {
                format!("exports.{name}: expected 1–4 parameters and integer capacity 1–16777216")
            })?
        } else {
            yom_mir::ForeignSignature::signed(&params).ok_or_else(invalid)?
        }
    };
    Ok(NativePlan {
        name: name.to_owned(),
        symbol: symbol.to_owned(),
        signature,
    })
}

/// Builds every export plan in sorted export-name order by a
/// pure deterministic helper independent of filesystem, source
/// spans, and `SourceMap`. Descriptor key order cannot change
/// the first error or the resulting plans; profile arrays keep
/// their order.
fn build_native_plans(
    schema: i64,
    package: &str,
    exports: &[(String, RawExport)],
) -> Result<Vec<NativePlan>, String> {
    let mut sorted_exports: Vec<&(String, RawExport)> = exports.iter().collect();
    sorted_exports.sort_by(|left, right| left.0.cmp(&right.0));
    sorted_exports
        .iter()
        .map(|(name, export)| build_native_plan(schema, package, name, export))
        .collect()
}

/// Validates one `native.json` descriptor for the package rooted at
/// `package_root`, minting one compiler-private virtual source file
/// per export in `sources` and returning the validated package.
///
/// `expected_package` is the manifest `[package] name`; the host
/// target is `yom_codegen::Target::DEFAULT`'s triple. The artifact
/// bytes are read once to verify the recorded SHA-256; nothing is
/// executed. Export semantics are first normalized into immutable
/// plans; virtual sources are minted only after every plan has
/// validated, so a rejection leaves `sources` unchanged.
pub(crate) fn validate_native_package(
    package_root: &Path,
    descriptor_path: &Path,
    expected_package: &str,
    sources: &mut SourceMap,
) -> Result<NativePackage, String> {
    // Defense in depth (the loader checks containment first): the
    // resolved descriptor must stay inside the resolved package
    // root and be a regular file, established via metadata before
    // any read so non-regular files never block here.
    let canonical_root = package_root
        .canonicalize()
        .map_err(|error| format!("package root cannot be resolved: {error}"))?;
    let canonical_descriptor = descriptor_path
        .canonicalize()
        .map_err(|error| format!("cannot resolve native descriptor: {error}"))?;
    if !canonical_descriptor.starts_with(&canonical_root) {
        return Err("native descriptor escapes the package directory".to_owned());
    }
    let metadata = fs::metadata(&canonical_descriptor)
        .map_err(|error| format!("cannot read native descriptor metadata: {error}"))?;
    if !metadata.is_file() {
        return Err("native descriptor is not a regular file".to_owned());
    }
    let text = fs::read_to_string(&canonical_descriptor)
        .map_err(|error| format!("cannot read native descriptor: {error}"))?;
    // Dispatch only; both readers validate the original bytes with duplicate
    // detection. Never use a last-key-wins projection for validation.
    let (raw, schema4_exports) = if schema4::selected(&text) {
        let (raw, exports) = schema4::read(&text)?;
        (raw, Some(exports))
    } else {
        (parse_descriptor(&text)?, None)
    };

    let schema = expect_integer(&raw.schema, "schema")?;
    if !(1..=4).contains(&schema) {
        return Err("field `schema` must be integer 1, 2, 3 or 4".to_owned());
    }
    if expect_integer(&raw.abi_major, "abi_major")? != 1 {
        return Err("field `abi_major` must be integer 1".to_owned());
    }
    let package = expect_string(&raw.package, "package")?;
    if schema == 4 {
        schema4::identifier(package, "package", true)?;
    } else {
        check_callable_name("package", package, "package")?;
    }
    if package != expected_package {
        return Err(format!(
            "field `package` must equal the manifest package name `{expected_package}`, got `{package}`"
        ));
    }
    let host_target = crate::target::DEFAULT_TARGET.triple();
    let target = expect_string(&raw.target, "target")?;
    if target != host_target {
        return Err(format!(
            "field `target` must equal the host target `{host_target}`, got `{target}`"
        ));
    }

    let artifact_path = expect_string(&raw.artifact.path, "artifact.path")?;
    let (artifact_file, artifact_kind) = resolve_artifact_path(package_root, artifact_path)?;
    let artifact_sha256 = expect_string(&raw.artifact.sha256, "artifact.sha256")?;
    if !is_lower_hex_digest(artifact_sha256) {
        return Err(
            "field `artifact.sha256` must be exactly 64 lowercase hexadecimal digits".to_owned(),
        );
    }
    let artifact_bytes = fs::read(&artifact_file)
        .map_err(|error| format!("cannot read native artifact: {error}"))?;
    let actual_sha256 = sha256_hex(&artifact_bytes);
    if actual_sha256 != artifact_sha256 {
        return Err(format!(
            "field `artifact.sha256` mismatch: descriptor records {artifact_sha256}, \
             artifact bytes hash to {actual_sha256}"
        ));
    }

    let mut names = std::collections::BTreeMap::new();
    let mut records = structured::Records::default();
    let mut outputs = std::collections::BTreeMap::new();
    let (plans, plan_digest) = if schema == 4 {
        let exports = schema4_exports.ok_or("schema: invalid schema 4 envelope")?;
        let (operations, digest) = schema4::plan(package, &exports)?;
        schema4::marker(&artifact_bytes, &digest)?;
        let mut plans = Vec::new();
        for operation in operations {
            let (params, types): (Vec<_>, Vec<_>) = operation.inputs.into_iter().unzip();
            let signature = if operation.result.is_object() {
                let output = structured::Output::new(&operation.result, &mut records);
                outputs.insert(operation.name.clone(), std::sync::Arc::new(output));
                yom_mir::ForeignSignature::structured(&types, operation.detail_capacity)
            } else {
                let result =
                    yom_types::Primitive::from_name(operation.result.as_str().unwrap()).unwrap();
                yom_mir::ForeignSignature::frame(&types, result, operation.detail_capacity)
            }
            .ok_or_else(|| format!("exports.{}: invalid frame signature", operation.name))?;
            names.insert(operation.name.clone(), params);
            plans.push(NativePlan {
                name: operation.name,
                symbol: operation.symbol,
                signature,
            });
        }
        (plans, Some(digest))
    } else {
        if raw.exports.0.is_empty() {
            return Err("field `exports` must be a nonempty object".to_owned());
        }
        (build_native_plans(schema, package, &raw.exports.0)?, None)
    };
    // Only validated single identifiers and fixed type constructors enter
    // these declarations. The ordinary registry supplies package/ordinal keys.
    let declarations = if schema == 4 {
        let mut source = String::from(concat!(
            "pub enum NativeFailureKind:\n    Transport\n    Protocol\n    Domain\n",
            "pub struct NativeFailure:\n    kind: NativeFailureKind\n    code: i32\n    detail: Option[buffer]\n",
        ));
        records.append_to(&mut source);
        let id = sources.add_file(format!("__native_{package}_types"), source);
        let tokens = yom_lexer::lex(sources.file(id).expect("new native type source"));
        let parsed = yom_parser::parse(&tokens.tokens);
        let resolved = yom_resolve::resolve_module(&parsed.module);
        if !tokens.diagnostics.is_empty() || !parsed.diagnostics.is_empty() || resolved.has_errors()
        {
            return Err("cannot resolve native failure declarations".into());
        }
        Some(std::sync::Arc::new(NativeDeclarations {
            module: parsed.module,
            resolution: resolved.resolution,
        }))
    } else {
        None
    };
    // Length framing keeps native paths (including non-UTF8 paths) distinct.
    // Hash only validated facts in canonical order, not JSON whitespace,
    // source identifiers, key order or local symbol allocation order.
    let mut identity = Sha256::new();
    for path in [&canonical_root, &canonical_descriptor] {
        let bytes = path.as_os_str().as_encoded_bytes();
        identity.update(bytes.len().to_le_bytes());
        identity.update(bytes);
    }
    if let Some(digest) = &plan_digest {
        identity.update(digest.as_bytes());
    }
    identity.update(schema.to_le_bytes());
    identity.update(1_u32.to_le_bytes()); // ABI major
    for token in [package, target, artifact_sha256] {
        identity.update(token.as_bytes());
        identity.update([0]);
    }
    for plan in &plans {
        identity.update(plan.symbol.as_bytes());
        identity.update([0]);
        for ty in plan.signature.params() {
            identity.update(ty.name().as_bytes());
            identity.update([0]);
        }
        identity.update([0]);
        if outputs.contains_key(&plan.name) {
            identity.update(b"structured");
        } else {
            identity.update(plan.signature.result().name().as_bytes());
        }
        identity.update([0]);
        identity.update(plan.signature.capacity().unwrap_or_default().to_le_bytes());
    }
    let mut exports = Vec::with_capacity(plans.len());
    for (index, plan) in plans.iter().enumerate() {
        let virtual_name = format!("__native_{package}_{}_{index}", plan.name);
        let file_id: SourceId = sources.add_file(virtual_name, plan.symbol.clone());
        let symbol_span = SourceSpan::from_bounds(file_id, 0, plan.symbol.len())
            .ok_or_else(|| "virtual native symbol span is out of range".to_owned())?;
        let mut operation = identity.clone();
        operation.update(plan.symbol.as_bytes());
        exports.push(NativeExport {
            structured: outputs.remove(&plan.name),
            operation: yom_hir::OperationId(operation.finalize().into()),
            input_names: names.remove(&plan.name).unwrap_or_default(),
            symbol: plan.symbol.clone(),
            signature: plan.signature,
            name: plan.name.clone(),
            symbol_span,
        });
    }

    Ok(NativePackage {
        package: package.to_owned(),
        artifact_file,
        artifact_sha256: artifact_sha256.to_owned(),
        plan_digest,
        declarations,
        artifact_kind,
        system_libraries: raw.system_libraries.0.clone(),
        exports,
    })
}

/// Builds the linker input for one validated native package.
pub(crate) fn native_link_input(package: &NativePackage) -> NativeLinkInput {
    NativeLinkInput {
        package: package.package.clone(),
        path: package.artifact_file.clone(),
        sha256: package.artifact_sha256.clone(),
        plan_digest: package.plan_digest.clone(),
        kind: package.artifact_kind,
        system_libraries: package.system_libraries.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_matches_the_standard_empty_and_abc_vectors() {
        // FIPS 180-4 example digests.
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn duplicate_top_level_keys_are_rejected() {
        let text = r#"{"schema": 1, "schema": 1}"#;
        let error = parse_descriptor(text).expect_err("duplicate key must reject");
        assert!(error.contains("duplicate key `schema`"), "{error}");
    }

    #[test]
    fn duplicate_export_keys_are_rejected() {
        let text = r#"{
            "schema": 1, "package": "bytecount", "abi_major": 1,
            "target": "x86_64-unknown-linux-gnu",
            "artifact": {"path": "lib/x.o", "sha256": "00"},
            "exports": {
                "count": {"symbol": "yom_bytecount_v1_count", "profile": "borrowed_bytes_to_int_v1"},
                "count": {"symbol": "yom_bytecount_v1_count", "profile": "borrowed_bytes_to_int_v1"}
            }
        }"#;
        let error = parse_descriptor(text).expect_err("duplicate export must reject");
        assert!(error.contains("duplicate key `count`"), "{error}");
    }

    fn descriptor_with_system_libraries(system_libraries: Option<&str>) -> String {
        let mut text = String::from(
            r#"{
                "schema": 1, "package": "bytecount", "abi_major": 1,
                "target": "x86_64-unknown-linux-gnu",
                "artifact": {"path": "lib/x.o", "sha256": "00"},
                "exports": {
                    "count": {"symbol": "yom_bytecount_v1_count", "profile": "borrowed_bytes_to_int_v1"}
                }"#,
        );
        if let Some(libraries) = system_libraries {
            text.push_str(",\n\"system_libraries\": ");
            text.push_str(libraries);
        }
        text.push_str("\n}");
        text
    }

    #[test]
    fn system_libraries_is_empty_when_absent() {
        let raw = parse_descriptor(&descriptor_with_system_libraries(None))
            .expect("descriptor without system_libraries is valid");
        assert!(raw.system_libraries.0.is_empty());
    }

    #[test]
    fn system_libraries_preserves_present_list_order() {
        let raw = parse_descriptor(&descriptor_with_system_libraries(Some(
            r#"["advapi32", "Ws2_32", "bcrypt_2"]"#,
        )))
        .expect("descriptor with system_libraries is valid");
        assert_eq!(
            raw.system_libraries.0,
            vec!["advapi32", "Ws2_32", "bcrypt_2"]
        );
    }

    #[test]
    fn duplicate_system_libraries_are_rejected() {
        let error = parse_descriptor(&descriptor_with_system_libraries(Some(
            r#"["ws2_32", "ws2_32"]"#,
        )))
        .expect_err("duplicate system library must reject");
        assert!(error.contains("system_libraries"), "{error}");
        assert!(error.contains("duplicate"), "{error}");
        assert!(error.contains("ws2_32"), "{error}");
    }

    #[test]
    fn duplicate_system_libraries_root_key_is_rejected() {
        let text = r#"{
            "schema": 1, "package": "bytecount", "abi_major": 1,
            "target": "x86_64-unknown-linux-gnu",
            "artifact": {"path": "lib/x.o", "sha256": "00"},
            "exports": {
                "count": {"symbol": "yom_bytecount_v1_count", "profile": "borrowed_bytes_to_int_v1"}
            },
            "system_libraries": [],
            "system_libraries": []
        }"#;
        let error = parse_descriptor(text).expect_err("duplicate root key must reject");
        assert!(
            error.contains("duplicate key `system_libraries`"),
            "{error}"
        );
    }

    #[test]
    fn invalid_system_library_names_are_rejected() {
        for invalid in [
            r#"[""]"#,
            r#"["1abc"]"#,
            r#"["-lssl"]"#,
            r#"["ssl.lib"]"#,
            r#"["foo-bar"]"#,
            r#"["../escape"]"#,
            r#"["foo bar"]"#,
            r#"["é"]"#,
        ] {
            let error = parse_descriptor(&descriptor_with_system_libraries(Some(invalid)))
                .expect_err("invalid system library name must reject");
            assert!(error.contains("system_libraries"), "{invalid}: {error}");
            assert!(error.contains("invalid library name"), "{invalid}: {error}");
        }
    }

    #[test]
    fn more_than_64_system_libraries_are_rejected() {
        let many: Vec<String> = (0..65).map(|index| format!("\"lib{index}\"")).collect();
        let list = format!("[{}]", many.join(", "));
        let error = parse_descriptor(&descriptor_with_system_libraries(Some(list.as_str())))
            .expect_err("65 system libraries must reject");
        assert!(error.contains("system_libraries"), "{error}");
        assert!(error.contains("64"), "{error}");

        let exactly_64: Vec<String> = (0..64).map(|index| format!("\"lib{index}\"")).collect();
        let list = format!("[{}]", exactly_64.join(", "));
        let raw = parse_descriptor(&descriptor_with_system_libraries(Some(list.as_str())))
            .expect("64 system libraries are allowed");
        assert_eq!(raw.system_libraries.0.len(), 64);
    }

    #[test]
    fn wrong_typed_system_libraries_are_rejected() {
        for wrong in [r#""ws2_32""#, "null", "{}"] {
            let error = parse_descriptor(&descriptor_with_system_libraries(Some(wrong)))
                .expect_err("non-array system_libraries must reject");
            assert!(error.contains("system_libraries"), "{wrong}: {error}");
        }

        let error = parse_descriptor(&descriptor_with_system_libraries(Some(r#"["ws2_32", 7]"#)))
            .expect_err("non-string entry must reject");
        assert!(error.contains("system_libraries"), "{error}");
        assert!(error.contains("string"), "{error}");
    }

    #[test]
    fn unknown_root_key_next_to_system_libraries_is_rejected() {
        let text = descriptor_with_system_libraries(Some(r#"["ws2_32"]"#)).replacen(
            "{\n",
            "{\n\"system_library\": [\"ws2_32\"],\n",
            1,
        );
        let error = parse_descriptor(&text).expect_err("unknown root key must reject");
        assert!(
            error.contains("field `system_library` is unknown"),
            "{error}"
        );
    }

    fn native_validator_root(label: &str) -> PathBuf {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "yom-driver-native-validator-{label}-{}-{counter}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("validator package root creates");
        root
    }

    fn write_native_descriptor(root: &Path, package: &str, exports_object: &str) -> PathBuf {
        fs::write(root.join("artifact.a"), b"native artifact").expect("artifact writes");
        let descriptor = format!(
            "{{\"schema\":2,\"package\":{},\"abi_major\":1,\"target\":{},\
             \"artifact\":{{\"path\":\"artifact.a\",\"sha256\":\"{}\"}},\
             \"exports\":{}}}",
            serde_json::to_string(package).expect("package quotes"),
            serde_json::to_string(crate::target::DEFAULT_TARGET.triple()).expect("target quotes"),
            sha256_hex(b"native artifact"),
            exports_object,
        );
        let path = root.join("native.json");
        fs::write(&path, descriptor).expect("validator descriptor writes");
        path
    }

    #[test]
    fn invalid_package_names_are_rejected_directly_by_the_validator() {
        // Direct validator coverage for names a Yom source cannot
        // import (Yom keywords and shape violations included). The
        // corpus is test-only: production validation never reads it.
        let corpus_path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-lab/sdk/yni/names.json");
        let corpus_text = fs::read_to_string(&corpus_path).expect("shared names corpus reads");
        let corpus: serde_json::Value =
            serde_json::from_str(&corpus_text).expect("shared names corpus parses");
        let rejected = corpus["rejected"]
            .as_array()
            .expect("shared names corpus rejected list");
        let fragments = [
            "invalid name shape",
            "Yom keyword",
            "reserved prefix",
            "reserved typedef",
            "C provider keyword",
            "Rust provider keyword",
        ];
        for (index, entry) in rejected.iter().enumerate() {
            let name = entry["name"].as_str().expect("corpus name is a string");
            let reason = entry["reason"].as_str().expect("corpus reason is a string");
            let root = native_validator_root(&format!("package-{index}"));
            let symbol = format!("yni_{name}_v1_ok");
            let exports_object = format!(
                "{{\"ok\":{{\"symbol\":{},\"profile\":[\"string\"]}}}}",
                serde_json::to_string(&symbol).expect("symbol quotes"),
            );
            let descriptor_path = write_native_descriptor(&root, name, &exports_object);
            let mut sources = SourceMap::new();
            let error = validate_native_package(&root, &descriptor_path, name, &mut sources)
                .expect_err("invalid package name must reject");
            assert!(error.contains("package"), "{name:?}: {error}");
            if !name.is_empty() {
                assert!(error.contains(name), "{name:?}: {error}");
            }
            assert!(error.contains(reason), "{name:?}: {error}");
            for fragment in fragments {
                if fragment != reason {
                    assert!(!error.contains(fragment), "{name:?}: {error}");
                }
            }
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn sorted_exports_project_deterministically() {
        let forward = "{\"status\":{\"symbol\":\"yni_bytecount_v1_status\",\
            \"profile\":[\"int\"]},\
            \"offset\":{\"symbol\":\"yni_bytecount_v1_offset\",\
            \"profile\":[\"string\",\"int\"]},\
            \"mix\":{\"symbol\":\"yni_bytecount_v1_mix\",\
            \"profile\":[\"int\",\"string\",\"int\",\"string\"]}}";
        let reverse = "{\"mix\":{\"symbol\":\"yni_bytecount_v1_mix\",\
            \"profile\":[\"int\",\"string\",\"int\",\"string\"]},\
            \"offset\":{\"symbol\":\"yni_bytecount_v1_offset\",\
            \"profile\":[\"string\",\"int\"]},\
            \"status\":{\"symbol\":\"yni_bytecount_v1_status\",\
            \"profile\":[\"int\"]}}";
        let mut projections = Vec::new();
        for (label, exports_object) in [("forward", forward), ("reverse", reverse)] {
            let root = native_validator_root(label);
            let descriptor_path = write_native_descriptor(&root, "bytecount", exports_object);
            let mut sources = SourceMap::new();
            let package =
                validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                    .expect("valid descriptor validates");
            let projection: Vec<(String, Vec<&str>, String, String)> = package
                .exports
                .iter()
                .enumerate()
                .map(|(index, export)| {
                    let file = sources
                        .file(export.symbol_span.file())
                        .expect("virtual file exists");
                    let params: Vec<&str> = export
                        .signature
                        .params()
                        .iter()
                        .map(|param| match *param {
                            yom_types::Primitive::Int => "int",
                            yom_types::Primitive::String => "string",
                            yom_types::Primitive::Buffer => "buffer",
                            _ => "unsupported",
                        })
                        .collect();
                    assert_eq!(
                        file.name(),
                        format!("__native_bytecount_{}_{index}", export.name),
                    );
                    (
                        export.name.clone(),
                        params,
                        file.name().to_owned(),
                        file.text().to_owned(),
                    )
                })
                .collect();
            projections.push(projection);
            let _ = fs::remove_dir_all(&root);
        }
        assert_eq!(projections.len(), 2);
        assert_eq!(projections[0], projections[1]);
        assert_eq!(projections[0][0].0, "mix");
        assert_eq!(projections[0][0].1, ["int", "string", "int", "string"]);
        assert_eq!(projections[0][1].0, "offset");
        assert_eq!(projections[0][1].1, ["string", "int"]);
        assert_eq!(projections[0][2].0, "status");
    }

    #[test]
    fn sorted_first_error_is_stable_under_key_reversal() {
        let cases = [
            "{\"test\":{\"symbol\":\"yni_bytecount_v1_test\",\
             \"profile\":[\"int\"]},\
             \"requires\":{\"symbol\":\"yni_bytecount_v1_requires\",\
             \"profile\":[\"int\"]}}",
            "{\"requires\":{\"symbol\":\"yni_bytecount_v1_requires\",\
             \"profile\":[\"int\"]},\
             \"test\":{\"symbol\":\"yni_bytecount_v1_test\",\
             \"profile\":[\"int\"]}}",
        ];
        let mut errors = Vec::new();
        for (index, exports_object) in cases.iter().enumerate() {
            let root = native_validator_root(&format!("first-error-{index}"));
            let descriptor_path = write_native_descriptor(&root, "bytecount", exports_object);
            let mut sources = SourceMap::new();
            let error = validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                .expect_err("invalid exports must reject");
            errors.push(error);
            let _ = fs::remove_dir_all(&root);
        }
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0], errors[1]);
        assert!(errors[0].contains("exports.requires"), "{}", errors[0]);
        assert!(errors[0].contains("Yom keyword"), "{}", errors[0]);
        assert!(!errors[0].contains("exports.test"), "{}", errors[0]);

        let root = native_validator_root("duplicate-exports");
        let duplicate = "{\"ok\":{\"symbol\":\"yni_bytecount_v1_ok\",\
            \"profile\":[\"int\"]},\
            \"ok\":{\"symbol\":\"yni_bytecount_v1_ok\",\"profile\":[\"int\"]}}";
        let descriptor_path = write_native_descriptor(&root, "bytecount", duplicate);
        let mut sources = SourceMap::new();
        let error = validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
            .expect_err("duplicate export keys must reject");
        assert!(error.contains("duplicate key `ok`"), "{error}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn native_plan_rejection_is_atomic() {
        // Sorted `a` is valid and sorted `z` has the wrong symbol.
        // Both JSON orders are exercised (and their exact errors
        // asserted) before the unchanged-map assertion, so the red
        // failure is the leaked virtual file for `a`, not setup or
        // the first order alone.
        let expected_error =
            "field `exports.z.symbol` requires a lowercase package and `yni_bytecount_v1_z`";
        let valid_a = "\"a\":{\"symbol\":\"yni_bytecount_v1_a\",\"profile\":[\"int\"]}";
        let wrong_z = "\"z\":{\"symbol\":\"yni_bytecount_v1_wrong\",\"profile\":[\"int\"]}";
        let orders = [
            format!("{{{valid_a},{wrong_z}}}"),
            format!("{{{wrong_z},{valid_a}}}"),
        ];
        let mut outcomes = Vec::new();
        for (index, exports_object) in orders.iter().enumerate() {
            let root = native_validator_root(&format!("plan-rejection-{index}"));
            let descriptor_path = write_native_descriptor(&root, "bytecount", exports_object);
            let mut sources = SourceMap::new();
            sources.add_file("preseeded.yom", "fn preseeded():\n");
            let before: Vec<(String, String)> = sources
                .files()
                .iter()
                .map(|file| (file.name().to_owned(), file.text().to_owned()))
                .collect();
            let error = validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                .expect_err("wrong z symbol must reject");
            assert_eq!(error, expected_error);
            let after: Vec<(String, String)> = sources
                .files()
                .iter()
                .map(|file| (file.name().to_owned(), file.text().to_owned()))
                .collect();
            outcomes.push((before, after));
            let _ = fs::remove_dir_all(&root);
        }
        assert_eq!(outcomes.len(), 2, "both JSON orders must be exercised");
        for (before, after) in &outcomes {
            assert_eq!(after, before, "rejection must not publish virtual files");
        }
    }

    fn write_native_plan_document(root: &Path, descriptor: &str) -> PathBuf {
        fs::write(root.join("artifact.a"), b"native artifact").expect("artifact writes");
        let path = root.join("native.json");
        fs::write(&path, descriptor).expect("validator descriptor writes");
        path
    }

    fn write_native_plan_descriptor(
        root: &Path,
        schema: i64,
        digest: &str,
        exports_object: &str,
    ) -> PathBuf {
        let descriptor = format!(
            "{{\"schema\":{schema},\"package\":\"bytecount\",\"abi_major\":1,\"target\":{},\
             \"artifact\":{{\"path\":\"artifact.a\",\"sha256\":\"{digest}\"}},\
             \"exports\":{exports_object}}}",
            serde_json::to_string(crate::target::DEFAULT_TARGET.triple()).expect("target quotes"),
        );
        write_native_plan_document(root, &descriptor)
    }

    fn native_plan_snapshot(sources: &SourceMap) -> Vec<(String, String)> {
        sources
            .files()
            .iter()
            .map(|file| (file.name().to_owned(), file.text().to_owned()))
            .collect()
    }

    #[test]
    fn native_plan_legacy_and_signed_count_are_distinct() {
        let digest = sha256_hex(b"native artifact");
        let legacy_exports = "{\"count\":{\"symbol\":\"yom_bytecount_v1_count\",\
            \"profile\":\"borrowed_bytes_to_int_v1\"}}";
        let signed_exports = "{\"count\":{\"symbol\":\"yni_bytecount_v1_count\",\
            \"profile\":[\"string\"]}}";
        let cases = [(1, legacy_exports), (2, signed_exports)];
        let mut signatures = Vec::new();
        for (index, (schema, exports_object)) in cases.iter().enumerate() {
            let root = native_validator_root(&format!("plan-count-{index}"));
            let descriptor_path =
                write_native_plan_descriptor(&root, *schema, &digest, exports_object);
            let mut sources = SourceMap::new();
            let package =
                validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                    .expect("valid count descriptor validates");
            assert_eq!(package.exports.len(), 1);
            assert_eq!(package.exports[0].name, "count");
            signatures.push(package.exports[0].signature);
            let _ = fs::remove_dir_all(&root);
        }
        assert_eq!(signatures[0], yom_mir::ForeignSignature::LegacyCount);
        assert!(matches!(
            signatures[1],
            yom_mir::ForeignSignature::Signed(_)
        ));
        for signature in &signatures {
            assert_eq!(
                signature.params().to_vec(),
                vec![yom_types::Primitive::String]
            );
            assert_eq!(signature.result(), yom_types::Primitive::Int);
            assert_eq!(signature.capacity(), None);
        }
    }

    #[test]
    fn native_plan_schema2_params_preserve_order() {
        let digest = sha256_hex(b"native artifact");
        let root = native_validator_root("plan-schema2-mix");
        let exports_object = "{\"mix\":{\"symbol\":\"yni_bytecount_v1_mix\",\
            \"profile\":[\"int\",\"string\",\"int\"]}}";
        let descriptor_path = write_native_plan_descriptor(&root, 2, &digest, exports_object);
        let mut sources = SourceMap::new();
        let package = validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
            .expect("valid mix descriptor validates");
        assert_eq!(package.exports[0].name, "mix");
        assert_eq!(
            package.exports[0].signature.params().to_vec(),
            vec![
                yom_types::Primitive::Int,
                yom_types::Primitive::String,
                yom_types::Primitive::Int
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn native_plan_schema3_owned_capacity_bounds() {
        let digest = sha256_hex(b"native artifact");
        let template = "{\"copy\":{\"symbol\":\"yni3_bytecount_v1_copy\",\
            \"profile\":[\"buffer\",\"string\"],\"result\":\"buffer\",\"capacity\":{capacity}}}";
        for (index, capacity) in [4, 1, 16_777_216].iter().enumerate() {
            let root = native_validator_root(&format!("plan-schema3-accept-{index}"));
            let exports_object = template.replace("{capacity}", &capacity.to_string());
            let descriptor_path = write_native_plan_descriptor(&root, 3, &digest, &exports_object);
            let mut sources = SourceMap::new();
            let package =
                validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                    .expect("valid schema 3 descriptor validates");
            let signature = package.exports[0].signature;
            assert!(matches!(signature, yom_mir::ForeignSignature::Owned(_)));
            assert_eq!(
                signature.params().to_vec(),
                vec![yom_types::Primitive::Buffer, yom_types::Primitive::String]
            );
            assert_eq!(signature.result(), yom_types::Primitive::Buffer);
            assert_eq!(signature.capacity(), Some(*capacity));
            let _ = fs::remove_dir_all(&root);
        }
        for (index, capacity) in [0, 16_777_217].iter().enumerate() {
            let root = native_validator_root(&format!("plan-schema3-reject-{index}"));
            let exports_object = template.replace("{capacity}", &capacity.to_string());
            let descriptor_path = write_native_plan_descriptor(&root, 3, &digest, &exports_object);
            let mut sources = SourceMap::new();
            sources.add_file("preseeded.yom", "fn preseeded():\n");
            let before = native_plan_snapshot(&sources);
            let error = validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                .expect_err("out-of-range capacity must reject");
            let after = native_plan_snapshot(&sources);
            let _ = fs::remove_dir_all(&root);
            assert_eq!(
                error,
                "exports.copy: expected 1–4 parameters and integer capacity 1–16777216"
            );
            assert_eq!(after, before);
        }
    }

    #[test]
    fn native_plan_owned_matrix() {
        let digest = sha256_hex(b"native artifact");
        let profiles: [(&str, &[yom_types::Primitive]); 2] = [
            ("[\"string\"]", &[yom_types::Primitive::String]),
            (
                "[\"buffer\",\"int\",\"string\",\"int\"]",
                &[
                    yom_types::Primitive::Buffer,
                    yom_types::Primitive::Int,
                    yom_types::Primitive::String,
                    yom_types::Primitive::Int,
                ],
            ),
        ];
        let results: [(&str, yom_types::Primitive); 2] = [
            ("string", yom_types::Primitive::String),
            ("buffer", yom_types::Primitive::Buffer),
        ];
        let capacities = [1_u32, 16_777_216_u32];
        let template = "{\"copy\":{\"symbol\":\"yni3_bytecount_v1_copy\",\
            \"profile\":{profile},\"result\":\"{result}\",\"capacity\":{capacity}}}";
        let mut successes = 0_usize;
        for (profile_index, &(profile, expected_params)) in profiles.iter().enumerate() {
            for (result_index, &(result, expected_result)) in results.iter().enumerate() {
                for (capacity_index, &capacity) in capacities.iter().enumerate() {
                    successes += 1;
                    let root = native_validator_root(&format!(
                        "plan-owned-matrix-{profile_index}-{result_index}-{capacity_index}"
                    ));
                    let exports_object = template
                        .replace("{profile}", profile)
                        .replace("{result}", result)
                        .replace("{capacity}", &capacity.to_string());
                    let descriptor_path =
                        write_native_plan_descriptor(&root, 3, &digest, &exports_object);
                    let mut sources = SourceMap::new();
                    let package =
                        validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                            .expect("valid schema 3 owned matrix descriptor validates");
                    assert_eq!(package.exports.len(), 1);
                    let export = &package.exports[0];
                    assert_eq!(export.name, "copy");
                    let file = sources
                        .file(export.symbol_span.file())
                        .expect("virtual file exists");
                    assert_eq!(file.text(), "yni3_bytecount_v1_copy");
                    assert!(matches!(
                        export.signature,
                        yom_mir::ForeignSignature::Owned(_)
                    ));
                    assert_eq!(export.signature.params().to_vec(), expected_params.to_vec());
                    assert_eq!(export.signature.result(), expected_result);
                    assert_eq!(export.signature.capacity(), Some(capacity));
                    let _ = fs::remove_dir_all(&root);
                }
            }
        }
        assert_eq!(successes, 8);

        let failures: [(&str, &str, &str); 3] = [
            (
                "[]",
                "string",
                "exports.copy: expected 1\u{2013}4 parameters and integer capacity 1\u{2013}16777216",
            ),
            (
                "[\"buffer\",\"int\",\"string\",\"int\",\"int\"]",
                "string",
                "field `exports.copy.profile` requires 1\u{2013}4 supported parameters",
            ),
            (
                "[\"string\"]",
                "int",
                "exports.copy.result requires string or buffer",
            ),
        ];
        for (index, &(profile, result, expected_error)) in failures.iter().enumerate() {
            let root = native_validator_root(&format!("plan-owned-matrix-reject-{index}"));
            let exports_object = template
                .replace("{profile}", profile)
                .replace("{result}", result)
                .replace("{capacity}", "1");
            let descriptor_path = write_native_plan_descriptor(&root, 3, &digest, &exports_object);
            let mut sources = SourceMap::new();
            sources.add_file("preseeded.yom", "fn preseeded():\n");
            let before = native_plan_snapshot(&sources);
            let error = validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                .expect_err("invalid schema 3 owned matrix descriptor must reject");
            let after = native_plan_snapshot(&sources);
            let _ = fs::remove_dir_all(&root);
            assert_eq!(error, expected_error);
            assert_eq!(after, before);
        }
    }

    #[test]
    fn f08_native_plan_wrong_marker_valid_artifact_digest_is_atomic() {
        let root = native_validator_root("wrong-plan-marker");
        let bytes = format!("YNI4-PLAN:{}\0", "0".repeat(64));
        let exports = serde_json::json!({"ok": {
            "symbol": "yni4_bytecount_v1_ok", "inputs": [],
            "result": "i32", "detail_capacity": 0
        }});
        let path = write_native_plan_descriptor(
            &root,
            4,
            &sha256_hex(bytes.as_bytes()),
            &exports.to_string(),
        );
        fs::write(root.join("artifact.a"), bytes).unwrap();
        let mut sources = SourceMap::new();
        sources.add_file("existing.yom", "fn main():\n    print(1)\n");
        let before = native_plan_snapshot(&sources);
        let error = validate_native_package(&root, &path, "bytecount", &mut sources).unwrap_err();
        let _ = fs::remove_dir_all(&root);
        assert!(error.starts_with("artifact.path:"), "{error}");
        assert_eq!(native_plan_snapshot(&sources), before);
    }

    #[test]
    fn native_plan_rejects_invalid_schema() {
        let digest = sha256_hex(b"native artifact");
        let root = native_validator_root("plan-schema5");
        let exports_object =
            "{\"count\":{\"symbol\":\"yni_bytecount_v1_count\",\"profile\":[\"string\"]}}";
        let descriptor_path = write_native_plan_descriptor(&root, 5, &digest, exports_object);
        let mut sources = SourceMap::new();
        sources.add_file("preseeded.yom", "fn preseeded():\n");
        let before = native_plan_snapshot(&sources);
        let error = validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
            .expect_err("schema 5 must reject");
        let after = native_plan_snapshot(&sources);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(error, "field `schema` must be integer 1, 2, 3 or 4");
        assert_eq!(after, before);
    }

    #[test]
    fn native_plan_rejects_result_and_capacity_below_schema3() {
        let digest = sha256_hex(b"native artifact");
        let schema1_exports = "{\"count\":{\"symbol\":\"yom_bytecount_v1_count\",\
            \"profile\":\"borrowed_bytes_to_int_v1\",\"result\":\"buffer\",\"capacity\":4}}";
        let schema2_exports = "{\"count\":{\"symbol\":\"yni_bytecount_v1_count\",\
            \"profile\":[\"string\"],\"result\":\"buffer\",\"capacity\":4}}";
        let cases = [(1, schema1_exports), (2, schema2_exports)];
        for (index, (schema, exports_object)) in cases.iter().enumerate() {
            let root = native_validator_root(&format!("plan-result-capacity-{index}"));
            let descriptor_path =
                write_native_plan_descriptor(&root, *schema, &digest, exports_object);
            let mut sources = SourceMap::new();
            sources.add_file("preseeded.yom", "fn preseeded():\n");
            let before = native_plan_snapshot(&sources);
            let error = validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                .expect_err("result/capacity below schema 3 must reject");
            let after = native_plan_snapshot(&sources);
            let _ = fs::remove_dir_all(&root);
            assert_eq!(error, "exports.count: result and capacity require schema 3");
            assert_eq!(after, before);
        }
    }

    #[test]
    fn native_plan_rejects_wrong_profile_and_symbol() {
        let digest = sha256_hex(b"native artifact");
        let schema1_wrong_symbol = "{\"count\":{\"symbol\":\"yni_bytecount_v1_count\",\
            \"profile\":\"borrowed_bytes_to_int_v1\"}}";
        let schema1_wrong_profile = "{\"count\":{\"symbol\":\"yom_bytecount_v1_count\",\
            \"profile\":\"other_v1\"}}";
        let schema2_buffer_param = "{\"count\":{\"symbol\":\"yni_bytecount_v1_count\",\
            \"profile\":[\"buffer\"]}}";
        let schema3_wrong_symbol = "{\"copy\":{\"symbol\":\"yni_bytecount_v1_copy\",\
            \"profile\":[\"buffer\",\"string\"],\"result\":\"buffer\",\"capacity\":4}}";
        let cases = [
            (
                1,
                schema1_wrong_symbol,
                "field `exports.count.symbol` must match yom_[a-z][a-z0-9_]*_v1_count, got `yni_bytecount_v1_count`",
            ),
            (
                1,
                schema1_wrong_profile,
                "field `exports.count.profile` must be exactly `borrowed_bytes_to_int_v1`",
            ),
            (
                2,
                schema2_buffer_param,
                "field `exports.count.profile` requires 1–4 supported parameters",
            ),
            (
                3,
                schema3_wrong_symbol,
                "field `exports.copy.symbol` requires a lowercase package and `yni3_bytecount_v1_copy`",
            ),
        ];
        for (index, (schema, exports_object, expected)) in cases.iter().enumerate() {
            let root = native_validator_root(&format!("plan-wrong-{index}"));
            let descriptor_path =
                write_native_plan_descriptor(&root, *schema, &digest, exports_object);
            let mut sources = SourceMap::new();
            sources.add_file("preseeded.yom", "fn preseeded():\n");
            let before = native_plan_snapshot(&sources);
            let error = validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                .expect_err("wrong symbol or profile must reject");
            let after = native_plan_snapshot(&sources);
            let _ = fs::remove_dir_all(&root);
            assert_eq!(error, *expected);
            assert_eq!(after, before);
        }
    }

    #[test]
    fn native_plan_rejects_duplicate_and_unknown_keys() {
        let digest = sha256_hex(b"native artifact");
        let target =
            serde_json::to_string(crate::target::DEFAULT_TARGET.triple()).expect("target quotes");
        let valid_export = "\"a\":{\"symbol\":\"yni_bytecount_v1_a\",\"profile\":[\"int\"]}";
        let valid_exports = format!("{{{valid_export}}}");
        let duplicate_exports = format!("{{{valid_export},{valid_export}}}");
        let unknown_export =
            "\"a\":{\"symbol\":\"yni_bytecount_v1_a\",\"profile\":[\"int\"],\"surprise\":1}";
        let unknown_export_exports = format!("{{{unknown_export}}}");
        let cases = vec![
            (
                "duplicate-schema",
                format!(
                    "{{\"schema\":2,\"schema\":2,\"package\":\"bytecount\",\"abi_major\":1,\
                     \"target\":{target},\"artifact\":{{\"path\":\"artifact.a\",\"sha256\":\"{digest}\"}},\
                     \"exports\":{valid_exports}}}"
                ),
                "duplicate key `schema` in native descriptor object",
            ),
            (
                "duplicate-export",
                format!(
                    "{{\"schema\":2,\"package\":\"bytecount\",\"abi_major\":1,\"target\":{target},\
                     \"artifact\":{{\"path\":\"artifact.a\",\"sha256\":\"{digest}\"}},\
                     \"exports\":{duplicate_exports}}}"
                ),
                "duplicate key `a` in exports object",
            ),
            (
                "unknown-root",
                format!(
                    "{{\"surprise\":1,\"schema\":2,\"package\":\"bytecount\",\"abi_major\":1,\
                     \"target\":{target},\"artifact\":{{\"path\":\"artifact.a\",\"sha256\":\"{digest}\"}},\
                     \"exports\":{valid_exports}}}"
                ),
                "field `surprise` is unknown in native descriptor object",
            ),
            (
                "unknown-export-key",
                format!(
                    "{{\"schema\":2,\"package\":\"bytecount\",\"abi_major\":1,\"target\":{target},\
                     \"artifact\":{{\"path\":\"artifact.a\",\"sha256\":\"{digest}\"}},\
                     \"exports\":{unknown_export_exports}}}"
                ),
                "field `exports.<name>.surprise` is unknown",
            ),
        ];
        for (label, descriptor, fragment) in &cases {
            let root = native_validator_root(&format!("plan-keys-{label}"));
            let descriptor_path = write_native_plan_document(&root, descriptor);
            let mut sources = SourceMap::new();
            sources.add_file("preseeded.yom", "fn preseeded():\n");
            let before = native_plan_snapshot(&sources);
            let error = validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                .expect_err("duplicate or unknown keys must reject");
            let after = native_plan_snapshot(&sources);
            let _ = fs::remove_dir_all(&root);
            assert!(error.contains(*fragment), "{label}: {error}");
            assert_eq!(after, before, "{label}");
        }
    }

    #[test]
    fn native_plan_success_plans_are_order_independent() {
        let export = |symbol: &str, profile: serde_json::Value| RawExport {
            symbol: serde_json::Value::String(symbol.to_owned()),
            profile,
            result: None,
            capacity: None,
        };
        let build = |reverse: bool| {
            let mut exports = vec![
                (
                    "a".to_owned(),
                    export("yni_bytecount_v1_a", serde_json::json!(["int"])),
                ),
                (
                    "b".to_owned(),
                    export("yni_bytecount_v1_b", serde_json::json!(["string", "int"])),
                ),
            ];
            if reverse {
                exports.reverse();
            }
            exports
        };
        let forward =
            build_native_plans(2, "bytecount", &build(false)).expect("valid exports build plans");
        let reverse =
            build_native_plans(2, "bytecount", &build(true)).expect("valid exports build plans");
        assert_eq!(forward, reverse);
        assert_eq!(forward.len(), 2);
        assert_eq!(forward[0].name, "a");
        assert_eq!(forward[0].symbol, "yni_bytecount_v1_a");
        assert_eq!(
            forward[0].signature.params().to_vec(),
            vec![yom_types::Primitive::Int]
        );
        assert_eq!(forward[1].name, "b");
        assert_eq!(forward[1].symbol, "yni_bytecount_v1_b");
        assert_eq!(
            forward[1].signature.params().to_vec(),
            vec![yom_types::Primitive::String, yom_types::Primitive::Int]
        );
    }

    #[test]
    fn native_plan_success_publishes_stable_virtual_sources() {
        let digest = sha256_hex(b"native artifact");
        let valid_a = "\"a\":{\"symbol\":\"yni_bytecount_v1_a\",\"profile\":[\"int\"]}";
        let valid_b = "\"b\":{\"symbol\":\"yni_bytecount_v1_b\",\"profile\":[\"string\",\"int\"]}";
        let orders = [
            format!("{{{valid_a},{valid_b}}}"),
            format!("{{{valid_b},{valid_a}}}"),
        ];
        let mut outcomes = Vec::new();
        for (index, exports_object) in orders.iter().enumerate() {
            let root = native_validator_root(&format!("plan-success-{index}"));
            let descriptor_path = write_native_plan_descriptor(&root, 2, &digest, exports_object);
            let mut sources = SourceMap::new();
            sources.add_file("preseeded.yom", "fn preseeded():\n");
            let package =
                validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
                    .expect("valid descriptors validate");
            assert_eq!(package.exports.len(), 2);
            assert_eq!(package.exports[0].name, "a");
            assert_eq!(package.exports[1].name, "b");
            outcomes.push(native_plan_snapshot(&sources));
            let _ = fs::remove_dir_all(&root);
        }
        assert_eq!(outcomes.len(), 2);
        assert_eq!(outcomes[0], outcomes[1]);
        assert_eq!(
            outcomes[0],
            vec![
                ("preseeded.yom".to_owned(), "fn preseeded():\n".to_owned()),
                (
                    "__native_bytecount_a_0".to_owned(),
                    "yni_bytecount_v1_a".to_owned()
                ),
                (
                    "__native_bytecount_b_1".to_owned(),
                    "yni_bytecount_v1_b".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn native_plan_bad_digest_wins_and_publishes_nothing() {
        let root = native_validator_root("plan-bad-digest");
        let wrong_digest = "0".repeat(64);
        let exports_object = "{\"a\":{\"symbol\":\"yni_bytecount_v1_a\",\"profile\":[\"int\"]},\
            \"z\":{\"symbol\":\"yni_bytecount_v1_wrong\",\"profile\":[\"int\"]}}";
        let descriptor_path = write_native_plan_descriptor(&root, 2, &wrong_digest, exports_object);
        let mut sources = SourceMap::new();
        sources.add_file("preseeded.yom", "fn preseeded():\n");
        let before = native_plan_snapshot(&sources);
        let error = validate_native_package(&root, &descriptor_path, "bytecount", &mut sources)
            .expect_err("wrong digest must reject before exports");
        let after = native_plan_snapshot(&sources);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(
            error,
            format!(
                "field `artifact.sha256` mismatch: descriptor records {wrong_digest}, \
                 artifact bytes hash to {}",
                sha256_hex(b"native artifact")
            )
        );
        assert_eq!(after, before);
    }

    #[test]
    fn native_link_input_copies_system_libraries() {
        let package = NativePackage {
            declarations: None,
            package: "bytecount".to_owned(),
            artifact_file: PathBuf::from("bytecount/lib/libbytecount.a"),
            artifact_sha256: "00".to_owned(),
            plan_digest: None,
            artifact_kind: NativeArtifactKind::Staticlib,
            system_libraries: vec!["ws2_32".to_owned(), "bcrypt".to_owned()],
            exports: Vec::new(),
        };
        let input = native_link_input(&package);
        assert_eq!(input.system_libraries, package.system_libraries);
        assert_eq!(input.package, "bytecount");
    }
}
