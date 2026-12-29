# DX.05 installed qualification probe

This tiny extension is test tooling only. `installed_hosts.py` packages
it into a minimal VSIX (deterministic stored zip) and installs that VSIX
— together with the candidate Yom VSIX — into a fresh isolated VS Code
profile with `code --install-extension`. Launches are ordinary VS Code
(`--user-data-dir`/`--extensions-dir`, no `--extensionDevelopmentPath`,
no `--extensionTestsPath`), so the candidate extension under test always
comes from the installed VSIX, never from the checkout.

The probe activates `onStartupFinished`, uses only public VS Code APIs,
records observable facts (installed extension identity/version/
`extensionPath`, commands, language ids, diagnostics, command results,
Yom output-channel CLI invocations, trust, PATH/`YOM_CC` facts) to the
JSON path in `YOM_INSTALLED_OBSERVATION`, and lets the harness terminate
the process tree. For the theme scenarios it writes the
`YOM_INSTALLED_READY` marker and holds the window open for a real
screenshot; API facts never substitute for visible rendering.

Scenarios are selected with `YOM_INSTALLED_SCENARIO`: `full`,
`stale-path`, `valid-override`, `missing-cli`, `missing-linker`,
`untrusted`, `save-failure`, `basic-check`, `basic-open`, `theme`.
