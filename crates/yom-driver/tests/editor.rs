//! Editor query tests (DX.09, interface freeze F-A3): facts come from
//! the recovered parse and the ordinary pipeline diagnostics, with no
//! code execution. Fixtures use the generated `yom new` starter shape.

use std::path::{Path, PathBuf};

use yom_driver::editor::{Analysis, analyze, analyze_workspace};

fn codes(analysis: &Analysis) -> Vec<String> {
    analysis
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

/// Byte offset just after the first occurrence of `needle`.
fn cursor_after(text: &str, needle: &str) -> usize {
    text.find(needle).expect("fixture needle") + needle.len()
}

const STARTER: &str = concat!(
    "fn add(a: int, b: int) -> int:\n",
    "    return a + b\n",
    "\n",
    "fn main():\n",
    "    print(add(2, 3))\n",
);

#[test]
fn partial_name_offers_only_the_known_declaration() {
    // The starter with `add(2, 3)` replaced by the partial name `ad`.
    let source = STARTER.replace("add(2, 3)", "ad");
    let analysis = analyze(&source, cursor_after(&source, "print(ad"));

    assert_eq!(analysis.completions, vec!["add".to_owned()]);
    assert_eq!(analysis.hover, None);
    assert_eq!(analysis.definition, None);
    // The enclosing `print` call is known even though `ad` is not.
    let signature = analysis.signature.as_ref().expect("print signature");
    assert_eq!(signature.label, "print(value) -> void");
    assert_eq!(signature.active, 0);
    assert!(
        codes(&analysis).iter().any(|code| code == "E2002"),
        "undefined partial name keeps E2002: {:?}",
        codes(&analysis)
    );
}

#[test]
fn unfinished_call_identifies_the_second_parameter() {
    let source = concat!(
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "\n",
        "fn main():\n",
        "    print(add(2, ",
    );
    let analysis = analyze(source, source.len());

    let signature = analysis.signature.expect("known callee signature");
    assert_eq!(signature.label, "add(a: int, b: int) -> int");
    assert_eq!(
        signature.parameters,
        vec!["a: int".to_owned(), "b: int".to_owned()]
    );
    assert_eq!(signature.active, 1);
    assert!(
        !analysis.diagnostics.is_empty(),
        "the incomplete buffer still reports its syntax errors"
    );
}

#[test]
fn hover_and_definition_on_a_call_point_to_the_declaration() {
    let cursor = cursor_after(STARTER, "print(add") - 1;
    let analysis = analyze(STARTER, cursor);

    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    assert_eq!(
        analysis.hover,
        Some("add(a: int, b: int) -> int".to_owned())
    );
    let declaration = STARTER.find("fn add").expect("declaration") + "fn ".len();
    assert_eq!(
        analysis.definition,
        Some(declaration..declaration + "add".len())
    );
    // The cursor is still in print's first argument, before add's '('.
    assert_eq!(analysis.signature.unwrap().label, "print(value) -> void");
}

#[test]
fn active_parameter_tracks_the_cursor_inside_a_call() {
    let first = analyze(STARTER, cursor_after(STARTER, "print(add("));
    let signature = first.signature.expect("first argument signature");
    assert_eq!(signature.active, 0);

    let second = analyze(STARTER, cursor_after(STARTER, "add(2,"));
    let signature = second.signature.expect("second argument signature");
    assert_eq!(signature.label, "add(a: int, b: int) -> int");
    assert_eq!(signature.active, 1);
}

#[test]
fn a_shadowing_local_wins_over_the_function_declaration() {
    let source = concat!(
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "\n",
        "fn main():\n",
        "    let add = 7\n",
        "    print(add)\n",
    );
    let analysis = analyze(source, cursor_after(source, "print(add"));

    assert_eq!(analysis.completions, vec!["add".to_owned()]);
    assert_eq!(analysis.hover, Some("add: int".to_owned()));
    let declaration = source.find("let add").expect("local declaration") + "let ".len();
    assert_eq!(
        analysis.definition,
        Some(declaration..declaration + "add".len())
    );
}

#[test]
fn inner_block_bindings_shadow_and_then_go_out_of_scope() {
    let source = concat!(
        "fn pick(value: int) -> int:\n",
        "    if value > 0:\n",
        "        let value = 2\n",
        "        return value\n",
        "    return value\n",
        "\n",
        "fn main():\n",
        "    print(pick(1))\n",
    );

    let inner = analyze(source, cursor_after(source, "        return value"));
    assert_eq!(inner.hover, Some("value: int".to_owned()));
    let inner_declaration = source.find("let value").expect("inner declaration") + "let ".len();
    assert_eq!(
        inner.definition,
        Some(inner_declaration..inner_declaration + "value".len())
    );

    let outer_cursor = cursor_after(source, "\n    return value");
    let outer = analyze(source, outer_cursor);
    let parameter_declaration = source.find("(value").expect("parameter declaration") + "(".len();
    assert_eq!(
        outer.definition,
        Some(parameter_declaration..parameter_declaration + "value".len())
    );
}

#[test]
fn out_of_scope_and_later_names_do_not_complete() {
    let source = concat!(
        "fn helper():\n",
        "    let secret = 1\n",
        "    print(secret)\n",
        "\n",
        "fn main():\n",
        "    print()\n",
        "    let later = 1\n",
        "    print(later)\n",
    );
    let analysis = analyze(source, cursor_after(source, "print()") - 1);

    assert!(
        !analysis.completions.iter().any(|name| name == "secret"),
        "another function's local must not leak: {:?}",
        analysis.completions
    );
    assert!(
        !analysis.completions.iter().any(|name| name == "later"),
        "a later local is not yet in scope: {:?}",
        analysis.completions
    );
    assert!(analysis.completions.iter().any(|name| name == "helper"));
    assert!(analysis.completions.iter().any(|name| name == "print"));
}

#[test]
fn ownership_errors_are_preserved_without_execution() {
    let source = concat!(
        "fn main():\n",
        "    let first = \"Yom\"\n",
        "    let second = first\n",
        "    print(first)\n",
    );
    let analysis = analyze(source, source.len());

    assert!(
        codes(&analysis).iter().any(|code| code == "E2001"),
        "use after move keeps E2001: {:?}",
        codes(&analysis)
    );
}

#[test]
fn hover_includes_declared_contracts() {
    let source = STARTER.replace(
        "    return",
        "    requires a >= 0\n    ensures result >= b\n    return",
    );
    let facts = analyze(&source, cursor_after(&source, "print(ad"));
    assert_eq!(
        facts.hover.as_deref(),
        Some("add(a: int, b: int) -> int\nrequires a >= 0\nensures result >= b")
    );
}

#[test]
fn contract_errors_are_preserved() {
    let source = concat!(
        "fn bad(x: int) -> int:\n",
        "    ensures print(x)\n",
        "    return x\n",
        "\n",
        "fn main():\n",
        "    print(bad(1))\n",
    );
    let analysis = analyze(source, source.len());

    assert!(
        codes(&analysis).iter().any(|code| code == "E2013"),
        "impure contract keeps E2013: {:?}",
        codes(&analysis)
    );
}

#[test]
fn method_call_hover_definition_and_signature_follow_the_receiver_type() {
    let source = concat!(
        "struct First:\n",
        "    value: int\n",
        "    fn choose(self, left: int, right: int) -> int:\n",
        "        requires left >= 0\n",
        "        return self.value + left + right\n",
        "\n",
        "struct Second:\n",
        "    value: int\n",
        "    fn choose(self, left: int, right: int) -> int:\n",
        "        requires right >= 0\n",
        "        return self.value - left - right\n",
        "\n",
        "fn main():\n",
        "    let first = First { value: 10 }\n",
        "    let second = Second { value: 20 }\n",
        "    print(first.choose(1, 2))\n",
        "    print(second.choose(3, 4))\n",
    );
    let first_declaration = source.find("fn choose").expect("first declaration") + "fn ".len();
    let second_declaration = source[first_declaration..]
        .find("fn choose")
        .expect("second declaration")
        + first_declaration
        + "fn ".len();

    let first = analyze(source, cursor_after(source, "first."));
    assert_eq!(
        first.hover.as_deref(),
        Some("choose(self, left: int, right: int) -> int\nrequires left >= 0")
    );
    assert_eq!(
        first.definition,
        Some(first_declaration..first_declaration + "choose".len())
    );

    let second = analyze(source, cursor_after(source, "second."));
    assert_eq!(
        second.hover.as_deref(),
        Some("choose(self, left: int, right: int) -> int\nrequires right >= 0")
    );
    assert_eq!(
        second.definition,
        Some(second_declaration..second_declaration + "choose".len())
    );

    let signature = analyze(source, cursor_after(source, "first.choose(1, "))
        .signature
        .expect("method signature");
    assert_eq!(
        signature.label,
        "choose(self, left: int, right: int) -> int"
    );
    assert_eq!(
        signature.parameters,
        vec!["left: int".to_owned(), "right: int".to_owned()]
    );
    assert_eq!(signature.active, 1);
}

#[test]
fn active_parameter_ignores_commas_in_struct_literals_and_nested_calls() {
    let source = concat!(
        "struct Point:\n",
        "    x: int\n",
        "    y: int\n",
        "\n",
        "fn add(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "\n",
        "fn consume(point: Point, left: int, right: int) -> int:\n",
        "    return point.x + left + right\n",
        "\n",
        "fn main():\n",
        "    let value = consume(Point { x: add(1, 2), y: 2 }, 3, 4)\n",
        "    print(value)\n",
    );
    let outer = analyze(
        source,
        cursor_after(source, "consume(Point { x: add(1, 2), y: 2 }, 3, "),
    );
    let signature = outer.signature.expect("outer call signature");
    assert_eq!(
        signature.label,
        "consume(point: Point, left: int, right: int) -> int"
    );
    assert_eq!(
        signature.parameters,
        vec![
            "point: Point".to_owned(),
            "left: int".to_owned(),
            "right: int".to_owned()
        ]
    );
    assert_eq!(signature.active, 2);

    let nested = analyze(source, cursor_after(source, "add(1,"));
    let nested_signature = nested.signature.expect("nested call signature");
    assert_eq!(nested_signature.label, "add(a: int, b: int) -> int");
    assert_eq!(nested_signature.active, 1);
}

#[test]
fn cursor_is_clamped_and_floored_to_a_character_boundary() {
    let source = format!("# \u{1f600}\n{STARTER}");
    let past_end = analyze(&source, usize::MAX);
    assert!(past_end.completions.iter().any(|name| name == "add"));

    let inside_emoji = source.find('\u{1f600}').expect("emoji") + 1;
    let analysis = analyze(&source, inside_emoji);
    assert_eq!(analysis.hover, None);
    assert_eq!(analysis.definition, None);
}

// -- Project-aware workspace analysis (editor-project.md) --

struct WorkspaceFixture {
    base: PathBuf,
    app: PathBuf,
    lib: PathBuf,
}

impl WorkspaceFixture {
    fn app_main(&self) -> PathBuf {
        self.app.join("src/main.yom")
    }

    fn lib_entry(&self) -> PathBuf {
        self.lib.join("src/lib.yom")
    }

    fn cleanup(&self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn write_workspace(label: &str, app_main: &str, lib_source: &str) -> WorkspaceFixture {
    let base = std::env::temp_dir().join(format!(
        "yom-editor-workspace-{label}-{}",
        std::process::id()
    ));
    let app = base.join("app");
    let lib = base.join("lib");
    std::fs::create_dir_all(app.join("src")).expect("app dirs");
    std::fs::create_dir_all(lib.join("src")).expect("lib dirs");
    std::fs::write(
        app.join("yom.toml"),
        "schema_version = 1\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n[dependencies]\narithmetic = { path = \"../lib\" }\n",
    )
    .expect("app manifest");
    std::fs::write(
        lib.join("yom.toml"),
        "schema_version = 1\n[package]\nname = \"arithmetic\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n",
    )
    .expect("lib manifest");
    std::fs::write(app.join("src/main.yom"), app_main).expect("app source");
    std::fs::write(lib.join("src/lib.yom"), lib_source).expect("lib source");
    WorkspaceFixture { base, app, lib }
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).expect("canonical fixture path")
}

#[test]
fn g1_identity_workspace_imported_struct_field() {
    let app = "import arithmetic
fn main():
    var size = arithmetic.make()
    print(size.width)
";
    let lib = "pub struct Size:
    width: int
pub fn make() -> Size:
    return Size { width: 7 }
";
    let fixture = write_workspace("g1-size", app, lib);
    let documents = vec![(fixture.app_main(), app.to_owned(), 1)];
    let roots = vec![fixture.app.clone(), fixture.lib.clone()];
    let local = analyze_workspace(&roots, &documents, 0, cursor_after(app, "print(si"))
        .expect("local query");
    let field = analyze_workspace(&roots, &documents, 0, cursor_after(app, "size.wi"))
        .expect("field query");
    assert!(
        local.analysis.diagnostics.is_empty(),
        "{:?}",
        local.analysis.diagnostics
    );
    assert_eq!(
        local.analysis.hover.as_deref(),
        Some("size: arithmetic.Size")
    );
    assert_eq!(field.analysis.hover.as_deref(), Some("width: int"));
    assert_eq!(field.analysis.completions, ["width"]);
    let start = lib.find("width").unwrap();
    assert_eq!(
        field.definition,
        Some((
            canonical(&fixture.lib_entry()),
            lib.into(),
            start..start + 5
        ))
    );
    assert_eq!(field.analysis.definition, None);
    fixture.cleanup();
}

#[test]
fn g1_identity_overlay_replaces_and_restores_checked_facts() {
    let lib = "pub struct Size:\n    width: int\npub fn make(n: int) -> Size:\n    return Size { width: n }\nfn masked():\n    print(0)\n";
    let app =
        "import arithmetic\nfn main():\n    let size = arithmetic.make(7)\n    print(size.width)\n";
    let fixture = write_workspace("g1-overlay", app, lib);
    let roots = vec![fixture.app.clone(), fixture.lib.clone()];
    for changed in [false, true, false] {
        let (source, exporter, label, signature) = if changed {
            (
                app.replace("(7)", "(true)"),
                format!("# 😀\n{}", lib.replace(": int", ": bool")),
                "width: bool",
                "make(n: bool) -> Size",
            )
        } else {
            (
                app.to_owned(),
                lib.to_owned(),
                "width: int",
                "make(n: int) -> Size",
            )
        };
        let mut docs = vec![(fixture.app_main(), source.clone(), 1)];
        if changed {
            docs.push((fixture.lib_entry(), exporter.clone(), 2));
        }
        let at =
            |needle| analyze_workspace(&roots, &docs, 0, cursor_after(&source, needle)).unwrap();
        let field = at("size.wi");
        assert!(
            field.analysis.diagnostics.is_empty(),
            "{:?}",
            field.analysis.diagnostics
        );
        assert_eq!(field.analysis.hover.as_deref(), Some(label));
        let start = exporter.find("width").unwrap();
        assert_eq!(
            field.definition,
            Some((canonical(&fixture.lib_entry()), exporter, start..start + 5))
        );
        assert_eq!(at("arithmetic.ma").analysis.completions, ["make"]);
        assert_eq!(
            at("arithmetic.make(").analysis.signature.unwrap().label,
            signature
        );
    }
    fixture.cleanup();
}

#[test]
fn g1_identity_trait_visibility_and_ambiguity() {
    let app =
        "import arithmetic\nfn main():\n    let p = arithmetic.make()\n    print(p.value())\n";
    let base =
        "pub struct Point:\n    x: int\npub fn make() -> Point:\n    return Point { x: 4 }\n";
    let method = "trait First:\n    fn value(self) -> int\nimpl First for Point:\n    fn value(self) -> int:\n        return self.x\n";
    let fixture = write_workspace("g1-visibility", app, base);
    let roots = vec![fixture.app.clone(), fixture.lib.clone()];
    for (exporter, visible) in [
        (format!("{base}{method}"), false),
        (format!("{base}pub {method}"), true),
        (
            format!(
                "{base}pub {method}pub {}",
                method.replace("First", "Second")
            ),
            false,
        ),
    ] {
        let docs = vec![
            (fixture.app_main(), app.into(), 1),
            (fixture.lib_entry(), exporter.clone(), 2),
        ];
        let result = analyze_workspace(&roots, &docs, 0, cursor_after(app, "p.va")).unwrap();
        assert_eq!(
            result.analysis.diagnostics.is_empty(),
            visible,
            "{:?}",
            result.analysis.diagnostics
        );
        if visible {
            let start = exporter.rfind("value").unwrap();
            assert_eq!(
                result.definition,
                Some((canonical(&fixture.lib_entry()), exporter, start..start + 5))
            );
            assert_eq!(result.analysis.hover.as_deref(), Some("value(self) -> int"));
            assert_eq!(result.analysis.completions, ["value"]);
        } else {
            assert!(result.analysis.completions.is_empty());
            assert_eq!(result.analysis.hover, None);
            assert_eq!(result.definition, None);
        }
    }
    fixture.cleanup();
}

#[test]
fn workspace_exporter_overlay_attributes_definition_hover_and_signature() {
    let app_text = concat!(
        "# app \u{96ea}\n",
        "import arithmetic\n",
        "\n",
        "fn local(value: int) -> int:\n",
        "    return value\n",
        "\n",
        "fn main():\n",
        "    print(arithmetic.answer(local(41)))\n",
    );
    // Distinct emoji+CRLF prefix: definition offsets are in this
    // text, never the importer's.
    let lib_overlay =
        "# \u{1f600} lib\r\npub fn answer(value: int) -> int:\r\n    return value\r\n";
    let fixture = write_workspace(
        "overlay",
        app_text,
        "pub fn answer() -> int:\n    return 1\n",
    );
    let documents = vec![
        (fixture.app_main(), app_text.to_owned(), 1),
        (fixture.lib_entry(), lib_overlay.to_owned(), 2),
    ];
    let roots = vec![fixture.app.clone(), fixture.lib.clone()];

    let cursor = app_text.find("arithmetic.answer").expect("call") + "arithmetic.".len() + 2;
    let result = analyze_workspace(&roots, &documents, 0, cursor).expect("project analysis");
    assert!(
        result.analysis.diagnostics.is_empty(),
        "{:?}",
        result.analysis.diagnostics
    );
    let declaration = lib_overlay.find("fn answer").expect("exporter declaration") + "fn ".len();
    assert_eq!(
        result.definition,
        Some((
            canonical(&fixture.lib_entry()),
            lib_overlay.to_owned(),
            declaration..declaration + "answer".len(),
        ))
    );
    assert_eq!(result.analysis.definition, None);
    assert_eq!(
        result.analysis.hover,
        Some("answer(value: int) -> int".to_owned())
    );

    let inside_call = cursor_after(app_text, "arithmetic.answer(");
    let signature_result =
        analyze_workspace(&roots, &documents, 0, inside_call).expect("project analysis");
    let signature = signature_result
        .analysis
        .signature
        .expect("imported signature");
    assert_eq!(signature.label, "answer(value: int) -> int");
    assert_eq!(signature.parameters, vec!["value: int".to_owned()]);
    assert_eq!(signature.active, 0);

    // Local definitions keep the target's own path and text.
    let local_cursor = app_text.find("answer(local").expect("local call") + "answer(".len() + 2;
    let local_result =
        analyze_workspace(&roots, &documents, 0, local_cursor).expect("project analysis");
    let local_declaration = app_text.find("fn local").expect("local declaration") + "fn ".len();
    assert_eq!(
        local_result.definition,
        Some((
            canonical(&fixture.app_main()),
            app_text.to_owned(),
            local_declaration..local_declaration + "local".len(),
        ))
    );

    fixture.cleanup();
}

#[test]
fn workspace_native_import_baseline() {
    let app = "import arithmetic\n\nfn main():\n    print(arithmetic.answer(41))\n";
    let source = "pub fn answer(value: int) -> int:\n    return value\n";
    let cursor = cursor_after(app, "arithmetic.an");
    let fixture = write_workspace("native-baseline", app, source);
    let documents = vec![(fixture.app_main(), app.to_owned(), 1)];
    let roots = vec![fixture.app.clone(), fixture.lib.clone()];
    let before = analyze_workspace(&roots, &documents, 0, cursor).expect("source project");
    assert!(before.analysis.diagnostics.is_empty());
    assert_eq!(
        before.definition,
        Some((canonical(&fixture.lib_entry()), source.to_owned(), 7..13))
    );

    // The historical editor stops at the native manifest, before descriptor I/O.
    std::fs::remove_file(fixture.lib_entry()).expect("remove source entry");
    std::fs::write(
        fixture.lib.join("yom.toml"),
        concat!(
            "schema_version = 1\n\n[package]\nname = \"arithmetic\"\n",
            "version = \"0.1.0\"\n\n[native]\ndescriptor = \"native.json\"\n",
        ),
    )
    .expect("native manifest");
    let after = analyze_workspace(&roots, &documents, 0, cursor).expect("native project");
    assert_eq!(codes(&after.analysis), ["E2024"]);
    let error = &after.analysis.diagnostics[0];
    assert_eq!(error.severity, yom_diagnostics::Severity::Error);
    let span = error.span.expect("import span");
    assert_eq!(span.start()..span.end(), 0..17);
    assert_eq!(
        error.message,
        "native package `arithmetic` is not supported by editor queries yet; \
         remove the native dependency or use `yom check`/`yom build`"
    );
    assert!(after.related.is_empty());
    assert_eq!(after.definition, None);
    assert_eq!(after.analysis.definition, None);
    fixture.cleanup();
}

#[test]
fn workspace_closed_dependency_diagnostics_anchor_on_the_import() {
    let app_text = "import arithmetic\n\nfn main():\n    print(arithmetic.broken())\n";
    let lib_source = "pub fn broken() -> int:\n    return \"x\"\n";
    let fixture = write_workspace("closed", app_text, lib_source);
    let documents = vec![(fixture.app_main(), app_text.to_owned(), 1)];
    let roots = vec![fixture.app.clone(), fixture.lib.clone()];

    let result =
        analyze_workspace(&roots, &documents, 0, app_text.len()).expect("project analysis");
    assert!(
        !result.analysis.diagnostics.is_empty(),
        "the dependency defect is reported, anchored in the importer"
    );
    let import_start = app_text.find("import arithmetic").expect("import");
    let import_range = import_start..import_start + "import arithmetic".len();
    assert!(
        result.analysis.diagnostics.iter().any(|diagnostic| {
            diagnostic.span.is_some_and(|span| {
                span.start() == import_range.start && span.end() == import_range.end
            })
        }),
        "primary span is the import statement: {:?}",
        result.analysis.diagnostics
    );
    let literal = lib_source.find("\"x\"").expect("dependency span");
    assert!(
        result.related.iter().any(|(_, path, text, range, _)| {
            *path == canonical(&fixture.lib_entry())
                && text.as_str() == lib_source
                && *range == (literal..literal + 3)
        }),
        "related carries the dependency span with its own text: {:?}",
        result.related
    );

    fixture.cleanup();
}

#[test]
fn workspace_open_dependency_diagnostics_stay_out_of_the_importer() {
    let app_text = "import arithmetic\n\nfn main():\n    print(arithmetic.broken())\n";
    let lib_source = "pub fn broken() -> int:\n    return \"x\"\n";
    let fixture = write_workspace("open-dep", app_text, lib_source);
    let documents = vec![
        (fixture.app_main(), app_text.to_owned(), 1),
        (fixture.lib_entry(), lib_source.to_owned(), 1),
    ];
    let roots = vec![fixture.app.clone(), fixture.lib.clone()];

    let result =
        analyze_workspace(&roots, &documents, 0, app_text.len()).expect("project analysis");
    assert!(
        result.analysis.diagnostics.is_empty(),
        "open dependency diagnostics belong to that document: {:?}",
        result.analysis.diagnostics
    );

    fixture.cleanup();
}

#[test]
fn workspace_private_export_is_rejected_at_the_use() {
    let app_text = "import arithmetic\n\nfn main():\n    print(arithmetic.secret())\n";
    let lib_source = "pub fn open() -> int:\n    return 1\n\nfn secret() -> int:\n    return 2\n";
    let fixture = write_workspace("private", app_text, lib_source);
    let documents = vec![(fixture.app_main(), app_text.to_owned(), 1)];
    let roots = vec![fixture.app.clone(), fixture.lib.clone()];

    let cursor = app_text.find("arithmetic.secret").expect("call") + "arithmetic.".len() + 2;
    let result = analyze_workspace(&roots, &documents, 0, cursor).expect("project analysis");
    assert!(
        codes(&result.analysis).iter().any(|code| code == "E2024"),
        "private export keeps E2024: {:?}",
        codes(&result.analysis)
    );
    assert_eq!(result.analysis.hover, None);
    assert_eq!(result.definition, None);

    fixture.cleanup();
}

#[test]
fn workspace_unauthorized_queries_fall_back_to_the_buffer() {
    let app_text = "import arithmetic\n\nfn main():\n    print(arithmetic.answer())\n";
    let fixture = write_workspace(
        "denied",
        app_text,
        "pub fn answer() -> int:\n    return 1\n",
    );
    let documents = vec![(fixture.app_main(), app_text.to_owned(), 1)];

    // No grants at all, and a grant that does not cover the sibling
    // dependency, both fall back without reading the dependency.
    assert!(analyze_workspace(&[], &documents, 0, 0).is_none());
    let app_only = std::slice::from_ref(&fixture.app);
    assert!(analyze_workspace(app_only, &documents, 0, 0).is_none());

    // A non-entry source in the package is not a selected graph node.
    let other = fixture.app.join("src/other.yom");
    std::fs::write(&other, "fn other():\n    print(1)\n").expect("other source");
    let other_documents = vec![(other, "fn other():\n    print(1)\n".to_owned(), 1)];
    let roots = vec![fixture.app.clone(), fixture.lib.clone()];
    assert!(analyze_workspace(&roots, &other_documents, 0, 0).is_none());

    // An out-of-range target cannot form a graph.
    assert!(analyze_workspace(&roots, &documents, 99, 0).is_none());

    // Versions from two editor URIs for a single source are incomparable.
    let mut aliases = documents.clone();
    aliases.push((canonical(&fixture.app_main()), String::new(), 42));
    assert!(analyze_workspace(&roots, &aliases, 0, 0).is_none());

    fixture.cleanup();
}

#[cfg(unix)]
#[test]
fn workspace_symlink_escape_is_denied_unless_the_target_is_granted() {
    let app_text = "import arithmetic\n\nfn main():\n    print(arithmetic.answer())\n";
    let fixture = write_workspace(
        "symlink",
        app_text,
        "pub fn answer() -> int:\n    return 1\n",
    );
    let vendor = fixture.app.join("vendor");
    std::fs::create_dir_all(&vendor).expect("vendor dir");
    std::os::unix::fs::symlink(&fixture.lib, vendor.join("arithmetic")).expect("lib symlink");
    std::fs::write(
        fixture.app.join("yom.toml"),
        "schema_version = 1\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n[dependencies]\narithmetic = { path = \"vendor/arithmetic\" }\n",
    )
    .expect("rewrite manifest");
    let documents = vec![(fixture.app_main(), app_text.to_owned(), 1)];

    assert!(
        analyze_workspace(std::slice::from_ref(&fixture.app), &documents, 0, 0).is_none(),
        "a symlink out of the granted root is denied"
    );
    let granted = analyze_workspace(
        &[fixture.app.clone(), fixture.lib.clone()],
        &documents,
        0,
        app_text.len(),
    )
    .expect("the same target is authorized when granted");
    assert!(granted.analysis.diagnostics.is_empty());

    fixture.cleanup();
}

#[test]
fn workspace_placeholders_stay_out_of_bare_completions() {
    let app_text = concat!(
        "import arithmetic\n",
        "\n",
        "fn main():\n",
        "    print(arithmetic.answer(1))\n",
        "    print()\n",
    );
    let fixture = write_workspace(
        "completions",
        app_text,
        "pub fn answer(value: int) -> int:\n    return value\n",
    );
    let documents = vec![(fixture.app_main(), app_text.to_owned(), 1)];
    let roots = vec![fixture.app.clone(), fixture.lib.clone()];

    let cursor = app_text.rfind("print()").expect("second print") + "print(".len();
    let result = analyze_workspace(&roots, &documents, 0, cursor).expect("project analysis");
    assert!(
        !result
            .analysis
            .completions
            .iter()
            .any(|name| name == "answer"),
        "import placeholders never complete bare: {:?}",
        result.analysis.completions
    );
    assert!(
        result
            .analysis
            .completions
            .iter()
            .any(|name| name == "arithmetic")
    );
    assert!(
        result
            .analysis
            .completions
            .iter()
            .any(|name| name == "print")
    );

    fixture.cleanup();
}
