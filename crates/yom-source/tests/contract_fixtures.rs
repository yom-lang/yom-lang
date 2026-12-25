//! Validation tests for the P0.12 contract fixture corpus.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use yom_source::{SourceId, SourceMap};

struct Fixture {
    id: String,
    path: String,
    expect: String,
    category: String,
    phase: String,
    expected_codes: Vec<String>,
}

fn contracts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fixtures")
        .join("contracts")
}

fn spec_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("docs")
        .join("CONTRACTS.md")
}

fn load_manifest() -> (Vec<Fixture>, Value) {
    let dir = contracts_dir();
    let text = fs::read_to_string(dir.join("manifest.json")).expect("manifest is readable");
    let value: Value = serde_json::from_str(&text).expect("manifest is valid JSON");
    assert_eq!(value["schema_version"], 1);
    assert!(
        value["description"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );

    let entries = value["fixtures"]
        .as_array()
        .expect("manifest has fixtures array");
    let fixtures = entries
        .iter()
        .map(|entry| {
            for key in [
                "id", "path", "expect", "category", "phase", "rule", "reason",
            ] {
                let text = entry[key].as_str().unwrap_or_else(|| {
                    panic!("contract fixture is missing string field `{key}`: {entry}")
                });
                assert!(!text.is_empty(), "contract fixture field `{key}` is empty");
            }
            let expected_codes = match entry.get("expected_codes") {
                Some(codes) => codes
                    .as_array()
                    .expect("expected_codes is an array")
                    .iter()
                    .map(|code| {
                        code.as_str()
                            .expect("diagnostic code is a string")
                            .to_owned()
                    })
                    .collect(),
                None => Vec::new(),
            };
            Fixture {
                id: entry["id"].as_str().expect("id").to_owned(),
                path: entry["path"].as_str().expect("path").to_owned(),
                expect: entry["expect"].as_str().expect("expect").to_owned(),
                category: entry["category"].as_str().expect("category").to_owned(),
                phase: entry["phase"].as_str().expect("phase").to_owned(),
                expected_codes,
            }
        })
        .collect();
    (fixtures, value)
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
    let (fixtures, value) = load_manifest();
    let dir = contracts_dir();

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
        assert_eq!(fixture.phase, "P1", "{} must target P1", fixture.id);
        assert!(
            fixture.expect == "accept" || fixture.expect == "reject",
            "unexpected expect value {}",
            fixture.expect
        );
        let expected_prefix = if fixture.expect == "accept" {
            accepted += 1;
            assert!(
                fixture.expected_codes.is_empty(),
                "accept fixture {} must not list expected_codes",
                fixture.id
            );
            "valid/"
        } else {
            rejected += 1;
            assert!(
                !fixture.expected_codes.is_empty(),
                "reject fixture {} must list expected_codes",
                fixture.id
            );
            "invalid/"
        };
        assert!(
            fixture.path.starts_with(expected_prefix),
            "fixture {} path {} is outside {expected_prefix}",
            fixture.id,
            fixture.path
        );
        for code in &fixture.expected_codes {
            assert_eq!(code.len(), 5, "code {code:?} must be five characters");
            assert!(code.starts_with('E'), "code {code:?} must start with E");
            assert!(
                code[1..].bytes().all(|byte| byte.is_ascii_digit()),
                "code {code:?} must end with four digits"
            );
            assert!(
                value["diagnostic_codes"].get(code).is_some(),
                "code {code} used by {} is documented in diagnostic_codes",
                fixture.id
            );
        }
        assert!(dir.join(&fixture.path).is_file());
    }

    assert_eq!(accepted, 6);
    assert_eq!(rejected, 18);
    assert_eq!(fixtures.len(), 24);

    for (subdir, expect_prefix) in [("valid", "valid/"), ("invalid", "invalid/")] {
        for entry in fs::read_dir(dir.join(subdir)).expect("contract fixture subdir readable") {
            let entry = entry.expect("directory entry readable");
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
                "unlisted contract fixture file {relative} (expect prefix {expect_prefix})"
            );
        }
    }

    for category in [
        "arithmetic",
        "void",
        "short-circuit",
        "control-flow",
        "primitives",
        "syntax",
        "placement",
        "scope",
        "type",
        "purity",
        "reserved",
    ] {
        assert!(
            fixtures.iter().any(|fixture| fixture.category == category),
            "no contract fixture covers category {category}"
        );
    }

    let diagnostic_codes = value["diagnostic_codes"]
        .as_object()
        .expect("diagnostic_codes object");
    for code in [
        "E1104", "E1106", "E1107", "E2002", "E2012", "E2013", "E2014",
    ] {
        assert!(
            diagnostic_codes.contains_key(code),
            "diagnostic_codes documents {code}"
        );
    }
    assert_eq!(value["fixture_count"], Value::Null);
}

#[test]
fn fixtures_load_through_the_source_map() {
    let dir = contracts_dir();
    let (fixtures, _) = load_manifest();
    let mut sources = SourceMap::new();
    for (index, fixture) in fixtures.iter().enumerate() {
        let id = sources
            .load_file(dir.join(&fixture.path))
            .unwrap_or_else(|error| panic!("contract fixture {} loads: {error}", fixture.id));
        assert_eq!(id, SourceId::from_index(index));
        let file = sources.file(id).expect("loaded fixture is in the map");
        assert!(
            !file.is_empty(),
            "contract fixture {} is not empty",
            fixture.id
        );
    }
    assert_eq!(sources.len(), fixtures.len());
}

#[test]
fn valid_contract_fixtures_are_well_formed_text() {
    let dir = contracts_dir();
    let (fixtures, _) = load_manifest();
    for fixture in fixtures.iter().filter(|fixture| fixture.expect == "accept") {
        let text = fixture_text(&dir, fixture);
        assert!(
            text.ends_with('\n'),
            "valid contract fixture {} ends with newline",
            fixture.id
        );
        assert!(text.contains("requires "), "{} has requires", fixture.id);
        assert!(text.contains("ensures "), "{} has ensures", fixture.id);
        for (line_number, line) in text.lines().enumerate() {
            let leading: String = line
                .chars()
                .take_while(|ch| *ch == ' ' || *ch == '\t')
                .collect();
            assert!(
                !leading.contains('\t'),
                "{}:{} uses tab indentation",
                fixture.path,
                line_number + 1
            );
            assert_eq!(
                leading.len() % 4,
                0,
                "{}:{} indentation is not a multiple of four spaces",
                fixture.path,
                line_number + 1
            );
        }
        // Clauses appear on their own indented lines at function-body depth and
        // only before ordinary top-level body statements.
        let mut in_function = false;
        let mut prefix_open = false;
        for line in text.lines() {
            if line.starts_with("fn ") || line.starts_with("pub fn ") {
                in_function = true;
                prefix_open = true;
                continue;
            }
            if !in_function {
                continue;
            }
            let trimmed = line.trim_start();
            if trimmed.is_empty() {
                continue;
            }
            let indent = line.len() - trimmed.len();
            if indent == 4 {
                let is_clause = trimmed.starts_with("requires ") || trimmed.starts_with("ensures ");
                if is_clause {
                    assert!(
                        prefix_open,
                        "{} has a clause after a body statement",
                        fixture.id
                    );
                } else {
                    prefix_open = false;
                }
            }
        }
        assert!(
            !prefix_open || text.contains("requires ") || text.contains("ensures "),
            "{} clause prefix tracking remained open without clauses",
            fixture.id
        );
    }
}

#[test]
fn invalid_contract_fixtures_contain_their_declared_defect() {
    let dir = contracts_dir();
    let (fixtures, _) = load_manifest();
    let text = |id: &str| fixture_text(&dir, fixture(&fixtures, id));

    let requires_after_ensures = text("invalid_requires_after_ensures");
    assert!(
        requires_after_ensures.find("ensures").expect("ensures")
            < requires_after_ensures.find("requires").expect("requires")
    );
    assert!(text("invalid_requires_after_statement").contains("let y = x\n    requires x > 0"));
    assert!(text("invalid_ensures_after_statement").contains("let y = x\n    ensures"));
    assert!(text("invalid_ensures_in_test").starts_with("test \"bad\":\n    ensures"));
    assert!(text("invalid_clause_in_nested_block").contains("\n        requires true"));
    assert!(text("invalid_requires_at_top_level").starts_with("requires true\n"));
    assert!(
        text("invalid_result_in_requires")
            .lines()
            .any(|line| line.trim_start().starts_with("requires result"))
    );
    let void_ensures = text("invalid_result_in_void_ensures");
    assert!(!void_ensures.lines().next().expect("fn line").contains("->"));
    assert!(
        void_ensures
            .lines()
            .any(|line| line.trim_start().starts_with("ensures result"))
    );
    assert!(text("invalid_result_in_body_unbound").contains("return result"));
    assert!(text("invalid_non_bool_requires").contains("requires x + 1"));
    assert!(text("invalid_non_bool_ensures").contains("ensures x\n"));
    assert!(text("invalid_effectful_call_requires").contains("requires helper(x)"));
    assert!(text("invalid_print_in_ensures").contains("ensures print(x)"));
    assert!(text("invalid_member_access_in_contract").contains("requires x.field == 1"));
    assert!(text("invalid_old_capture_p1").contains("old(x)"));
    assert!(text("invalid_invariant_p1").contains("\n    invariant x > 0"));
    assert!(
        text("invalid_local_in_requires")
            .find("requires local")
            .expect("requires local")
            < text("invalid_local_in_requires")
                .find("let local")
                .expect("let local")
    );
    assert!(
        text("invalid_malformed_clause_missing_expr")
            .lines()
            .any(|line| line.trim() == "requires")
    );
}

#[test]
fn specification_documents_the_phase1_contract_profile_and_codes() {
    let spec = fs::read_to_string(spec_path()).expect("CONTRACTS.md readable");
    for needle in [
        "Phase 1 normative profile",
        "Diagnostic precedence",
        "expected_codes",
        "Phase 1 diagnostic codes",
        "Phase boundaries",
        "P2.17",
        "P2.18",
        "P5 | No contract work package",
        "precondition failed",
        "postcondition failed",
        "result",
        "abort",
        "reserved",
    ] {
        assert!(
            spec.contains(needle),
            "CONTRACTS.md must mention {needle:?}"
        );
    }
    let (fixtures, manifest) = load_manifest();
    let diagnostic_codes = manifest["diagnostic_codes"]
        .as_object()
        .expect("diagnostic_codes object");
    for code in diagnostic_codes.keys() {
        assert!(
            spec.contains(code),
            "CONTRACTS.md must document manifest diagnostic code {code}"
        );
    }
    let manifest_text =
        fs::read_to_string(contracts_dir().join("manifest.json")).expect("manifest readable");
    for fixture in fixtures {
        assert!(
            manifest_text.contains(&format!("\"{}\"", fixture.id)),
            "manifest serializes fixture id {}",
            fixture.id
        );
    }
}
