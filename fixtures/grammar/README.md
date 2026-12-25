# Core grammar fixtures (Phase 0 freeze, P0.02)

This corpus freezes the positive and negative fixture expectations for the
foundation EBNF in [`docs/GRAMMAR.md`](../../docs/GRAMMAR.md). It covers only
the core grammar; extended syntax from later phases (`match`, `for`, `with`,
`?`, `unsafe`, `parallel`, `resource`, `extern "C"`, generic bracket types)
is intentionally absent and must be added with fixtures before adoption.

- `manifest.json` is the machine-readable list of fixtures. Every entry has
  `id`, `path`, `expect` (`accept` or `reject`), `category`, `rule` and
  `reason`.
- `valid/` contains programs the Phase 1 lexer/parser must accept.
- `invalid/` contains programs the Phase 1 lexer/parser must reject with a
  diagnostic in the listed category.

Phase 0 validates the corpus itself (valid UTF-8 through `yom_source`, unique
IDs, listed files present, valid fixtures use four-space indentation with no
tab indentation, invalid fixtures match their declared defect) in
`crates/yom-source/tests/grammar_fixtures.rs`. Phase 1 lexer/parser tests
consume the same manifest and assert accept/reject plus expected spans.
