//! Project manifest discovery and parsing for local Yom modules (ADR-010).
//!
//! A project is identified by a `yom.toml` file:
//!
//! ```toml
//! schema_version = 1
//!
//! [package]
//! name = "calculator"
//! version = "0.1.0"
//! entry = "src/main.yom"
//!
//! A native package instead declares `[native] descriptor =
//! "native.json"` and no `[package] entry` (ADR-034); exactly one of
//! the two is required.
//! [dependencies]
//! arithmetic = { path = "../arithmetic" }
//! ```
//!
//! Only this deliberately small manifest subset is accepted. Unknown
//! sections or keys are errors rather than silently ignored, so a
//! typo cannot change dependency resolution silently.

use std::fs;
use std::path::{Component, Path, PathBuf};

/// One local path dependency declared by a manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Dependency {
    /// The dependency name and import qualifier.
    pub name: String,
    /// Absolute (or manifest-dir-joined) path to the dependency project.
    pub path: PathBuf,
}

/// A validated `yom.toml` project manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Manifest {
    /// Path of the manifest file.
    pub path: PathBuf,
    /// Directory that contains `yom.toml`; dependency paths are relative
    /// to this directory.
    pub root: PathBuf,
    /// Package name from `[package]`.
    pub package_name: String,
    /// Package version from `[package]`.
    pub version: String,
    /// Entry source file resolved against `root`; `None` exactly
    /// when `native_descriptor` is `Some` (ADR-034).
    pub entry: Option<PathBuf>,
    /// Native descriptor file resolved against `root`; `None` for an
    /// ordinary source package (ADR-034).
    pub native_descriptor: Option<PathBuf>,
    /// Declared local dependencies in declaration order.
    pub dependencies: Vec<Dependency>,
}

impl Manifest {
    /// Looks up a declared dependency by its import qualifier.
    pub(crate) fn dependency(&self, name: &str) -> Option<&Dependency> {
        self.dependencies
            .iter()
            .find(|dependency| dependency.name == name)
    }

    /// Returns the declared dependency names in deterministic order.
    pub(crate) fn dependency_names(&self) -> String {
        if self.dependencies.is_empty() {
            return "none".to_owned();
        }
        self.dependencies
            .iter()
            .map(|dependency| dependency.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Returns the nearest `yom.toml` at or above the source file's directory,
/// if one exists. Single-file programs with no manifest keep the existing
/// bundled-only imports.
pub(crate) fn find_manifest_for_file(source: &Path) -> Option<PathBuf> {
    let absolute = absolute_path(source);
    let mut directory = absolute.parent()?;
    loop {
        let candidate = directory.join("yom.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        directory = directory.parent()?;
    }
}

/// Loads the project manifest governing `entry`, if any.
pub(crate) fn load_project_for_entry(entry: &Path) -> Result<Option<Manifest>, String> {
    match find_manifest_for_file(entry) {
        Some(path) => load_manifest(&path).map(Some),
        None => Ok(None),
    }
}

/// Parses and validates one `yom.toml` manifest.
pub(crate) fn load_manifest(path: &Path) -> Result<Manifest, String> {
    let absolute_path_value = absolute_path(path);
    let text = fs::read_to_string(&absolute_path_value).map_err(|error| {
        format!(
            "cannot read manifest `{}`: {error}",
            absolute_path_value.display()
        )
    })?;
    let root = absolute_path_value
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));

    let mut section = String::new();
    let mut schema_version: Option<u64> = None;
    let mut package_name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut entry: Option<String> = None;
    let mut native_descriptor: Option<String> = None;
    let mut native_seen = false;
    let mut dependencies: Vec<Dependency> = Vec::new();
    let mut seen_dependency_names: Vec<String> = Vec::new();

    for (index, raw_line) in text.lines().enumerate() {
        let line_number = index + 1;
        let without_comment = strip_comment(raw_line);
        let line = without_comment.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            if !line.ends_with(']') {
                return Err(format!(
                    "`{}` line {}: malformed section header `{line}`",
                    absolute_path_value.display(),
                    line_number
                ));
            }
            let name = line[1..line.len() - 1].trim();
            match name {
                "package" | "dependencies" | "native" => {
                    if name == "native" {
                        native_seen = true;
                    }
                    section = name.to_owned()
                }
                other => {
                    return Err(format!(
                        "`{}` line {}: unsupported section `[{other}]`; expected [package], [native] or [dependencies]",
                        absolute_path_value.display(),
                        line_number
                    ));
                }
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!(
                "`{}` line {}: expected `key = value`",
                absolute_path_value.display(),
                line_number
            ));
        };
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() {
            return Err(format!(
                "`{}` line {}: missing key before `=`",
                absolute_path_value.display(),
                line_number
            ));
        }
        match section.as_str() {
            "" => {
                if key != "schema_version" {
                    return Err(format!(
                        "`{}` line {}: unknown top-level key `{key}`; expected schema_version",
                        absolute_path_value.display(),
                        line_number
                    ));
                }
                let parsed = value.parse::<u64>().map_err(|_| {
                    format!(
                        "`{}` line {}: schema_version must be an integer",
                        absolute_path_value.display(),
                        line_number
                    )
                })?;
                if schema_version.replace(parsed).is_some() {
                    return Err(format!(
                        "`{}` line {}: duplicate schema_version",
                        absolute_path_value.display(),
                        line_number
                    ));
                }
            }
            "package" => {
                let parsed = parse_string(value).map_err(|message| {
                    format!(
                        "`{}` line {}: {message}",
                        absolute_path_value.display(),
                        line_number
                    )
                })?;
                match key {
                    "name" => {
                        if package_name.replace(parsed).is_some() {
                            return Err(format!(
                                "`{}` line {}: duplicate [package] key `name`",
                                absolute_path_value.display(),
                                line_number
                            ));
                        }
                    }
                    "version" => {
                        if version.replace(parsed).is_some() {
                            return Err(format!(
                                "`{}` line {}: duplicate [package] key `version`",
                                absolute_path_value.display(),
                                line_number
                            ));
                        }
                    }
                    "entry" => {
                        if entry.replace(parsed).is_some() {
                            return Err(format!(
                                "`{}` line {}: duplicate [package] key `entry`",
                                absolute_path_value.display(),
                                line_number
                            ));
                        }
                    }
                    other => {
                        return Err(format!(
                            "`{}` line {}: unknown [package] key `{other}`; expected name, version or entry",
                            absolute_path_value.display(),
                            line_number
                        ));
                    }
                }
            }
            "native" => {
                let parsed = parse_string(value).map_err(|message| {
                    format!(
                        "`{}` line {}: {message}",
                        absolute_path_value.display(),
                        line_number
                    )
                })?;
                match key {
                    "descriptor" => {
                        if native_descriptor.replace(parsed).is_some() {
                            return Err(format!(
                                "`{}` line {}: duplicate [native] key `descriptor`",
                                absolute_path_value.display(),
                                line_number
                            ));
                        }
                    }
                    other => {
                        return Err(format!(
                            "`{}` line {}: unknown [native] key `{other}`; expected descriptor",
                            absolute_path_value.display(),
                            line_number
                        ));
                    }
                }
            }
            "dependencies" => {
                if !is_identifier(key) {
                    return Err(format!(
                        "`{}` line {}: dependency name `{key}` is not an identifier",
                        absolute_path_value.display(),
                        line_number
                    ));
                }
                if key == "std" {
                    return Err(format!(
                        "`{}` line {}: dependency name `std` is reserved for bundled modules",
                        absolute_path_value.display(),
                        line_number
                    ));
                }
                if seen_dependency_names.iter().any(|seen| seen == key) {
                    return Err(format!(
                        "`{}` line {}: duplicate dependency `{key}`",
                        absolute_path_value.display(),
                        line_number
                    ));
                }
                let dependency_path = parse_dependency_path(value).map_err(|message| {
                    format!(
                        "`{}` line {}: {message}",
                        absolute_path_value.display(),
                        line_number
                    )
                })?;
                let dependency_path = if dependency_path.is_absolute() {
                    dependency_path
                } else {
                    root.join(dependency_path)
                };
                seen_dependency_names.push(key.to_owned());
                dependencies.push(Dependency {
                    name: key.to_owned(),
                    path: dependency_path,
                });
            }
            _ => unreachable!("section was validated above"),
        }
    }

    let schema_version = schema_version.ok_or_else(|| {
        format!(
            "`{}`: missing `schema_version = 1`",
            absolute_path_value.display()
        )
    })?;
    if schema_version != 1 {
        return Err(format!(
            "`{}`: unsupported schema_version {schema_version}; expected 1",
            absolute_path_value.display()
        ));
    }
    let package_name = package_name.ok_or_else(|| {
        format!(
            "`{}`: missing [package] name",
            absolute_path_value.display()
        )
    })?;
    if !is_identifier(&package_name) {
        return Err(format!(
            "`{}`: package name `{package_name}` is not an identifier",
            absolute_path_value.display()
        ));
    }
    if package_name == "std" {
        return Err(format!(
            "`{}`: package name `std` is reserved for bundled modules",
            absolute_path_value.display()
        ));
    }
    let version = version.ok_or_else(|| {
        format!(
            "`{}`: missing [package] version",
            absolute_path_value.display()
        )
    })?;
    if version.trim().is_empty() {
        return Err(format!(
            "`{}`: [package] version must not be empty",
            absolute_path_value.display()
        ));
    }
    // ADR-034: a `[native]` section must carry its descriptor, and
    // must never be combined with a `[package] entry` (a source
    // package carries no `[native]` section at all).
    if native_seen && native_descriptor.is_none() {
        return Err(format!(
            "`{}`: [native] section is present but has no descriptor; \
             expected [native] descriptor = \"native.json\"",
            absolute_path_value.display()
        ));
    }
    if native_seen && entry.is_some() {
        return Err(format!(
            "`{}`: [native] descriptor cannot be combined with [package] entry; \
             a package is either a source package or a native package",
            absolute_path_value.display()
        ));
    }
    // ADR-034: exactly one of an ordinary source entry and a native
    // descriptor is allowed; both or neither is an error.
    if entry.is_some() == native_descriptor.is_some() {
        return Err(format!(
            "`{}`: exactly one of [package] entry (source package) or \
             [native] descriptor (native package) is required",
            absolute_path_value.display()
        ));
    }
    if native_descriptor.is_some() && !dependencies.is_empty() {
        return Err(format!(
            "`{}`: schema 1 native packages cannot declare [dependencies]",
            absolute_path_value.display()
        ));
    }
    let entry = match entry {
        Some(entry_text) => Some(
            resolve_package_relative(&root, &entry_text, "[package] entry")
                .map_err(|message| format!("`{}`: {message}", absolute_path_value.display()))?,
        ),
        None => None,
    };
    let native_descriptor = match native_descriptor {
        Some(descriptor_text) => Some(
            resolve_package_relative(&root, &descriptor_text, "[native] descriptor")
                .map_err(|message| format!("`{}`: {message}", absolute_path_value.display()))?,
        ),
        None => None,
    };
    Ok(Manifest {
        path: absolute_path_value,
        root,
        package_name,
        version,
        entry,
        native_descriptor,
        dependencies,
    })
}

/// Resolves a manifest-declared package-relative path (entry or
/// native descriptor) against `root`, rejecting empty, absolute and
/// escaping spellings: the path must be relative with no `..`, root
/// or prefix component.
fn resolve_package_relative(root: &Path, text: &str, label: &str) -> Result<PathBuf, String> {
    let path = Path::new(text);
    if text.trim().is_empty()
        || path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(format!(
            "{label} must be a relative path inside the package, got {text:?}"
        ));
    }
    Ok(root.join(path))
}

fn absolute_path(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// Removes a `#` comment that is outside a quoted string.
fn strip_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    for (index, character) in line.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
        } else if character == '"' {
            in_string = true;
        } else if character == '#' {
            return &line[..index];
        }
    }
    line
}

/// Parses one double-quoted manifest string with the common TOML escapes.
fn parse_string(value: &str) -> Result<String, String> {
    let mut chars = value.char_indices();
    let Some((_, first)) = chars.next() else {
        return Err("expected a double-quoted string".to_owned());
    };
    if first != '"' {
        return Err(format!("expected a double-quoted string, found `{value}`"));
    }
    let mut result = String::new();
    let mut escaped = false;
    let mut ended_at = None;
    for (index, character) in chars {
        if escaped {
            result.push(match character {
                '"' => '"',
                '\\' => '\\',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                other => {
                    return Err(format!("unsupported string escape `\\{other}`"));
                }
            });
            escaped = false;
            continue;
        }
        match character {
            '\\' => escaped = true,
            '"' => {
                ended_at = Some(index + character.len_utf8());
                break;
            }
            other => result.push(other),
        }
    }
    if escaped {
        return Err("unterminated string escape".to_owned());
    }
    let Some(end) = ended_at else {
        return Err("unterminated string".to_owned());
    };
    if value[end..].trim() != "" {
        return Err(format!(
            "unexpected text after string literal: `{}`",
            value[end..].trim()
        ));
    }
    Ok(result)
}

/// Parses the inline table accepted for a dependency: `{ path = "..." }`.
fn parse_dependency_path(value: &str) -> Result<PathBuf, String> {
    let value = value.trim();
    let Some(inner) = value.strip_prefix('{').and_then(|v| v.strip_suffix('}')) else {
        return Err(format!(
            "expected a dependency table like `{{ path = \"../library\" }}`, found `{value}`"
        ));
    };
    let Some((key, raw_path)) = inner.split_once('=') else {
        return Err(format!(
            "expected a dependency table like `{{ path = \"../library\" }}`, found `{value}`"
        ));
    };
    if key.trim() != "path" {
        return Err(format!(
            "unsupported dependency key `{}`; only `path` is accepted",
            key.trim()
        ));
    }
    let path_text = parse_string(raw_path.trim())?;
    if path_text.trim().is_empty() {
        return Err("dependency path must not be empty".to_owned());
    }
    Ok(PathBuf::from(path_text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_alpha_4_manifest_shape() {
        let root = std::env::temp_dir().join(format!("yom-manifest-test-{}", std::process::id()));
        let _ = fs::create_dir_all(root.join("src"));
        let path = root.join("yom.toml");
        fs::write(
            &path,
            concat!(
                "schema_version = 1 # manifest schema\n",
                "\n",
                "[package]\n",
                "name = \"calculator\"\n",
                "version = \"0.1.0\"\n",
                "entry = \"src/main.yom\"\n",
                "\n",
                "[dependencies]\n",
                "arithmetic = { path = \"../arithmetic\" }\n",
            ),
        )
        .expect("manifest writes");
        let manifest = load_manifest(&path).expect("valid manifest");
        assert_eq!(manifest.package_name, "calculator");
        assert_eq!(manifest.version, "0.1.0");
        assert_eq!(manifest.entry, Some(root.join("src").join("main.yom")));
        assert_eq!(manifest.native_descriptor, None);
        assert_eq!(manifest.dependencies.len(), 1);
        assert_eq!(manifest.dependencies[0].name, "arithmetic");
        assert_eq!(
            manifest.dependencies[0].path,
            root.join("..").join("arithmetic")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_entry_combined_with_native_section() {
        // ADR-034: a source entry plus any [native] section (empty
        // or with a descriptor) is rejected, as is an empty [native]
        // section with no descriptor.
        for source in [
            "schema_version = 1\n[package]\nname = \"a\"\nversion = \"1\"\nentry = \"src/main.yom\"\n\n[native]\n",
            "schema_version = 1\n[package]\nname = \"a\"\nversion = \"1\"\nentry = \"src/main.yom\"\n\n[native]\ndescriptor = \"native.json\"\n",
            "schema_version = 1\n[package]\nname = \"a\"\nversion = \"1\"\n\n[native]\n",
        ] {
            let root = std::env::temp_dir().join(format!(
                "yom-manifest-native-conflict-{}-{}",
                std::process::id(),
                source.len()
            ));
            let _ = fs::create_dir_all(&root);
            let path = root.join("yom.toml");
            fs::write(&path, source).expect("manifest writes");
            assert!(load_manifest(&path).is_err(), "must reject: {source:?}");
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn rejects_unknown_keys_and_reserved_or_escaping_values() {
        for source in [
            "schema_version = 2\n[package]\nname = \"a\"\nversion = \"1\"\nentry = \"src/main.yom\"\n",
            "schema_version = 1\n[package]\nname = \"a\"\nversion = \"1\"\nentry = \"../outside.yom\"\n",
            "schema_version = 1\n[package]\nname = \"a\"\nname = \"b\"\nversion = \"1\"\nentry = \"src/main.yom\"\n",
            "schema_version = 1\n[package]\nname = \"a\"\nversion = \"1\"\nentry = \"src/main.yom\"\nentry = \"src/other.yom\"\n",
            "schema_version = 1\n[package]\nname = \"a\"\nversion = \"1\"\nversion = \"2\"\nentry = \"src/main.yom\"\n",
            "schema_version = 1\n[package]\nname = \"a\"\nversion = \"1\"\nentry = \"src/main.yom\"\n[dependencies]\nstd = { path = \"../std\" }\n",
            "schema_version = 1\n[package]\nname = \"std\"\nversion = \"1\"\nentry = \"src/main.yom\"\n",
            "schema_version = 1\n[package]\nname = \"a\"\nversion = \"1\"\nentry = \"src/main.yom\"\n[dependencies]\na = { version = \"1\" }\n",
            "schema_version = 1\n[package]\nname = \"a\"\nversion = \"1\"\nentry = \"src/main.yom\"\n[unknown]\nx = 1\n",
        ] {
            let root = std::env::temp_dir().join(format!(
                "yom-manifest-invalid-{}-{}",
                std::process::id(),
                source.len()
            ));
            let _ = fs::create_dir_all(&root);
            let path = root.join("yom.toml");
            fs::write(&path, source).expect("manifest writes");
            assert!(load_manifest(&path).is_err(), "must reject: {source:?}");
            let _ = fs::remove_dir_all(&root);
        }
    }
}
