//! Validation tests for the Phase 0 core-grammar fixture corpus.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use yom_source::{SourceId, SourceMap};

const CATEGORIES: [&str; 5] = [
    "indentation",
    "expression",
    "statement",
    "string",
    "lexical",
];

struct Fixture {
    id: String,
    path: String,
    expect: String,
    category: String,
}

fn grammar_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("grammar")
}

fn load_manifest() -> (PathBuf, Vec<Fixture>) {
    let dir = grammar_dir();
    let text = fs::read_to_string(dir.join("manifest.json")).expect("manifest is readable");
    let value: Value = serde_json::from_str(&text).expect("manifest is valid JSON");
    assert_eq!(value["schema_version"], 1);

    let entries = value["fixtures"]
        .as_array()
        .expect("manifest has a fixtures array");
    let fixtures = entries
        .iter()
        .map(|entry| {
            for key in ["id", "path", "expect", "category", "rule", "reason"] {
                let text = entry[key].as_str().unwrap_or_else(|| {
                    panic!("fixture entry is missing string field `{key}`: {entry}")
                });
                assert!(!text.is_empty(), "fixture field `{key}` is empty");
            }
            Fixture {
                id: entry["id"].as_str().expect("id is a string").to_owned(),
                path: entry["path"].as_str().expect("path is a string").to_owned(),
                expect: entry["expect"]
                    .as_str()
                    .expect("expect is a string")
                    .to_owned(),
                category: entry["category"]
                    .as_str()
                    .expect("category is a string")
                    .to_owned(),
            }
        })
        .collect();
    (dir, fixtures)
}

fn fixture<'a>(fixtures: &'a [Fixture], id: &str) -> &'a Fixture {
    fixtures
        .iter()
        .find(|fixture| fixture.id == id)
        .unwrap_or_else(|| panic!("fixture `{id}` is listed in the manifest"))
}

fn fixture_text(dir: &Path, fixture: &Fixture) -> String {
    fs::read_to_string(dir.join(&fixture.path))
        .unwrap_or_else(|error| panic!("fixture `{}` is readable: {error}", fixture.path))
}

#[test]
fn manifest_is_complete_and_deterministic() {
    let (dir, fixtures) = load_manifest();
    assert!(!fixtures.is_empty(), "fixture corpus is not empty");

    let mut ids = HashSet::new();
    let mut paths = HashSet::new();
    let mut accepted = 0;
    let mut rejected = 0;

    for fixture in &fixtures {
        assert!(
            ids.insert(fixture.id.clone()),
            "duplicate id {}",
            fixture.id
        );
        assert!(
            paths.insert(fixture.path.clone()),
            "duplicate path {}",
            fixture.path
        );
        assert!(
            fixture.expect == "accept" || fixture.expect == "reject",
            "unexpected expect value {}",
            fixture.expect
        );
        assert!(
            CATEGORIES.contains(&fixture.category.as_str()),
            "unexpected category {}",
            fixture.category
        );

        let expected_prefix = if fixture.expect == "accept" {
            accepted += 1;
            "valid/"
        } else {
            rejected += 1;
            "invalid/"
        };
        assert!(
            fixture.path.starts_with(expected_prefix),
            "fixture {} path {} is outside {expected_prefix}",
            fixture.id,
            fixture.path
        );

        let path = dir.join(&fixture.path);
        assert!(path.is_file(), "fixture file missing: {}", path.display());
    }

    assert_eq!(accepted, 6);
    assert_eq!(rejected, 10);

    for (subdir, expect) in [("valid", "valid/"), ("invalid", "invalid/")] {
        for entry in fs::read_dir(dir.join(subdir)).expect("fixture subdirectory is readable") {
            let entry = entry.expect("directory entry is readable");
            let path = entry.path();
            assert_eq!(
                path.extension().and_then(|extension| extension.to_str()),
                Some("yom"),
                "unexpected non-.yom fixture file {}",
                path.display()
            );
            let relative = format!(
                "{subdir}/{}",
                path.file_name()
                    .expect("file name exists")
                    .to_string_lossy()
            );
            assert!(
                paths.contains(&relative),
                "unlisted fixture file {relative} (expect prefix {expect})"
            );
        }
    }

    for category in [
        "indentation",
        "expression",
        "statement",
        "string",
        "lexical",
    ] {
        assert!(
            fixtures.iter().any(|fixture| fixture.category == category),
            "no fixture covers category {category}"
        );
    }
}

#[test]
fn fixtures_load_through_the_source_map() {
    let (dir, fixtures) = load_manifest();
    let mut sources = SourceMap::new();

    for (index, fixture) in fixtures.iter().enumerate() {
        let id = sources
            .load_file(dir.join(&fixture.path))
            .unwrap_or_else(|error| panic!("fixture {} loads as UTF-8: {error}", fixture.id));
        assert_eq!(id, SourceId::from_index(index));
        let file = sources.file(id).expect("loaded fixture is in the map");
        assert!(!file.is_empty(), "fixture {} is not empty", fixture.id);
        assert!(
            file.line_text(1).is_some(),
            "fixture {} has a first line",
            fixture.id
        );
        if fixture.expect == "accept" {
            assert!(
                file.text().ends_with('\n'),
                "valid fixture {} ends with a newline",
                fixture.id
            );
        }
    }
    assert_eq!(sources.len(), fixtures.len());
}

#[test]
fn valid_fixtures_use_four_space_indentation() {
    let (dir, fixtures) = load_manifest();

    for fixture in fixtures.iter().filter(|fixture| fixture.expect == "accept") {
        let text = fixture_text(&dir, fixture);
        let mut indented_lines = 0;
        for (index, line) in text.lines().enumerate() {
            let leading: String = line
                .chars()
                .take_while(|character| *character == ' ' || *character == '\t')
                .collect();
            assert!(
                !leading.contains('\t'),
                "{}:{} uses tab indentation",
                fixture.path,
                index + 1
            );
            assert_eq!(
                leading.len() % 4,
                0,
                "{}:{} indentation is not a multiple of four spaces",
                fixture.path,
                index + 1
            );
            if !leading.is_empty() {
                indented_lines += 1;
            }
        }
        assert!(
            indented_lines > 0,
            "valid fixture {} should contain at least one indented line",
            fixture.id
        );
    }
}

#[test]
fn invalid_fixtures_contain_their_declared_defect() {
    let (dir, fixtures) = load_manifest();

    let text = |id: &str| fixture_text(&dir, fixture(&fixtures, id));

    assert!(
        text("invalid_tab_indentation")
            .lines()
            .any(|line| line.starts_with('\t'))
    );
    assert!(
        text("invalid_two_space_indent")
            .lines()
            .any(|line| line.starts_with("  ") && !line.starts_with("   "))
    );
    assert!(
        text("invalid_misaligned_dedent")
            .lines()
            .any(|line| line.starts_with("      ") && !line.starts_with("       "))
    );
    assert_eq!(
        text("invalid_missing_indent"),
        "fn main():\nlet value = 1\n"
    );
    assert!(text("invalid_chained_comparison").contains("a < b < c"));
    assert!(text("invalid_assignment_expression").contains("= x = 1"));
    assert!(text("invalid_missing_operand").contains("1 +\n"));
    assert!(text("invalid_escape_sequence").contains(r"\q"));
    assert!(text("invalid_unterminated_string").contains("\"unterminated\n"));
    assert!(text("invalid_identifier_starts_with_digit").contains("1value"));
}
