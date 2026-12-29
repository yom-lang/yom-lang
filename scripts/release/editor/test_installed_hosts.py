import copy
import hashlib
import io
import json
import os
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

import installed_hosts as installed


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _facts(**overrides):
    facts = {
        "vscodeVersion": "1.151.1",
        "yomLanguageRegistered": True,
        "yomExtension": {
            "id": "yom-language.yom",
            "version": "0.1.1",
            "extensionPath": r"C:\work\profile\extensions\yom-language.yom-0.1.1",
        },
        "probeExtension": {
            "id": "local.yom-installed-qualification-probe",
            "version": "0.1.0",
            "extensionPath": r"C:\work\profile\extensions\local.yom-installed-qualification-probe-0.1.0",
        },
        "yomCommands": ["yom.build", "yom.check", "yom.run", "yom.test"],
        "processPathHasYomBin": True,
        "isTrusted": True,
        "cliPath": {"globalValue": None, "machineValue": r"C:\override dir\yom.exe"},
        "languageId": "yom",
        "helloCheck": _clean(),
    }
    facts.update(overrides)
    return facts


def _clean():
    return {"attempted": True, "cancelled": False, "timedOut": False, "parseError": False, "resultDiagnostics": 0, "diagnostics": []}


def _cancelled():
    return {"attempted": True, "cancelled": True, "timedOut": False, "diagnostics": [], "stdout": ""}


def _full_facts():
    facts = _facts()
    facts["main"] = {"languageId": "yom", "check": _clean()}
    facts["hello"] = {"languageId": "yom"}
    facts["helloCleanCheck"] = _clean()
    facts["badCheck"] = {
        "attempted": True,
        "diagnostics": [
            {
                "code": "E1001",
                "startLine": 1,
                "startCharacter": 17,
                "endLine": 1,
                "endCharacter": 18,
            }
        ],
    }
    facts["liveSave"] = {
        "cleared": True, "returned": True, "skipped": True,
        "diagnostics": facts["badCheck"]["diagnostics"], "invocationsSince": [],
    }
    facts["correctionSave"] = {
        "cleared": True,
        "diagnosticsAfter": [],
        "invocationsSince": [["yom", "check", "bad.yom"]],
    }
    facts["saveCheck"] = {
        "diagnosticReturned": True,
        "invocationsSince": [["yom", "check", "bad.yom"]],
    }
    facts["run"] = {
        "attempted": True,
        "cancelled": False,
        "exitCode": 0,
        "stdout": "Yom\nYom\nYom\n",
    }
    facts["test"] = {
        "attempted": True,
        "cancelled": False,
        "exitCode": 0,
        "stdout": "addition ... ok\n1 passed\n",
    }
    facts["build"] = {
        "attempted": True,
        "cancelled": False,
        "exitCode": 0,
        "outputPath": r"C:\work\target\hello.exe",
        "artifactExists": True,
    }
    facts["coreExamples"] = [
        {"name": name, "languageId": "yom", "check": _clean()}
        for name in installed.CORE_EXAMPLE_NAMES
    ]
    facts["snippet"] = {
        "providerFound": True,
        "inserted": True,
        "text": "fn main():\n    else if true:\n        print(0)\n",
    }
    facts["indentation"] = {"insertSpaces": True, "tabSize": 4, "newLineText": "    "}
    return facts


def _full_harness():
    return {
        "host": "windows",
        "envInitial": {"host": "windows", "clOnPath": False, "includePresent": False, "libPresent": False},
        "builtDirectRun": {"exitCode": 0, "stdout": "Yom\nYom\nYom\n"},
    }


class ParsingTests(unittest.TestCase):
    def test_archive_and_vsix_names(self):
        self.assertEqual(
            installed.parse_cli_archive_name("yom-v0.1.0-alpha.2-linux-x86_64.tar.gz"),
            ("0.1.0-alpha.2", "linux-x86_64"),
        )
        self.assertEqual(
            installed.parse_cli_archive_name("yom-v0.1.0-windows-x86_64.zip"),
            ("0.1.0", "windows-x86_64"),
        )
        with self.assertRaises(ValueError):
            installed.parse_cli_archive_name("yom-release.zip")
        self.assertEqual(installed.parse_vsix_name("yom-0.1.1.vsix"), "0.1.1")
        with self.assertRaises(ValueError):
            installed.parse_vsix_name("other-0.1.1.vsix")

    def test_sha256sums_strict(self):
        digest = _sha(b"x")
        parsed = installed.parse_sha256sums(f"{digest}  yom-0.1.1.vsix\n")
        self.assertEqual(parsed, {"yom-0.1.1.vsix": digest})
        with self.assertRaises(ValueError):
            installed.parse_sha256sums(f"{digest} yom-0.1.1.vsix\n")  # one space
        with self.assertRaises(ValueError):
            installed.parse_sha256sums("not-a-hash  file\n")
        with self.assertRaises(ValueError):
            installed.parse_sha256sums("")
        with self.assertRaises(ValueError):
            installed.parse_sha256sums(f"{digest}  a\n{digest}  a\n")

    def test_verify_file_sha256(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "f.bin"
            path.write_bytes(b"payload")
            self.assertEqual(installed.verify_file_sha256(path, _sha(b"payload"), "file"), _sha(b"payload"))
            with self.assertRaises(ValueError):
                installed.verify_file_sha256(path, _sha(b"other"), "file")
            with self.assertRaises(ValueError):
                installed.verify_file_sha256(Path(tmp) / "missing", _sha(b"x"), "file")
            with self.assertRaises(ValueError):
                installed.verify_file_sha256(path, "XYZ", "file")

    def test_run_and_artifact_parsing(self):
        sha = "a" * 40
        view = installed.parse_gh_run_view(
            {"headSha": sha.upper(), "status": "completed", "conclusion": "success", "url": "u"},
            sha,
        )
        self.assertEqual(view["headSha"], sha)
        with self.assertRaises(ValueError):
            installed.parse_gh_run_view(
                {"headSha": "b" * 40, "status": "completed", "conclusion": "success"}, sha
            )
        with self.assertRaises(ValueError):
            installed.parse_gh_run_view(
                {"headSha": sha, "status": "completed", "conclusion": "failure"}, sha
            )
        names = installed.parse_gh_artifacts(
            {
                "artifacts": [
                    {"name": "yom-release-linux-x86_64-1"},
                    {"name": "yom-release-linux-x86_64-3"},
                    {"name": "yom-release-linux-x86_64-2", "expired": True},
                ]
            }
        )
        self.assertEqual(
            installed.select_latest_artifact(names, "yom-release-linux-x86_64-"),
            "yom-release-linux-x86_64-3",
        )
        with self.assertRaises(ValueError):
            installed.select_latest_artifact(names, "yom-vsix-")

    def test_linux_path_helper_and_path_compare(self):
        bindir = Path("/home/u/.local/opt/yom/bin")
        current = os.pathsep.join(["/usr/bin", "/home/u/.local/opt/yom/bin"])
        refreshed = installed.linux_path_with_bin(current, bindir)
        self.assertEqual(refreshed, os.pathsep.join(["/home/u/.local/opt/yom/bin", "/usr/bin"]))
        self.assertTrue(installed.paths_equal(r"C:\A\yom.exe", r"c:\a\YOM.EXE", "windows"))
        self.assertFalse(installed.paths_equal("/A/yom", "/a/yom", "linux"))


class ExtractionTests(unittest.TestCase):
    def test_zip_slip_and_symlink_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bad = root / "bad.zip"
            with zipfile.ZipFile(bad, "w") as archive:
                archive.writestr("../escape.txt", "x")
            with self.assertRaises(ValueError):
                installed.extract_zip_safe(bad, root / "out")
            linked = root / "linked.zip"
            with zipfile.ZipFile(linked, "w") as archive:
                info = zipfile.ZipInfo("link")
                info.external_attr = 0o120000 << 16
                archive.writestr(info, "target")
            with self.assertRaises(ValueError):
                installed.extract_zip_safe(linked, root / "out2")
            good = root / "good.zip"
            with zipfile.ZipFile(good, "w") as archive:
                archive.writestr("pkg/bin/yom.exe", "bin")
            installed.extract_zip_safe(good, root / "out3")
            self.assertTrue((root / "out3" / "pkg" / "bin" / "yom.exe").is_file())

    def test_tar_slip_and_link_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for label, build in (
                ("slip", lambda a: a.addfile(_tar_info("../../escape"), io.BytesIO(b"x"))),
                ("symlink", lambda a: a.addfile(_tar_link("./link", "target"))),
            ):
                archive_path = root / f"{label}.tar.gz"
                with tarfile.open(archive_path, "w:gz") as archive:
                    build(archive)
                with self.assertRaises(ValueError, msg=label):
                    installed.extract_tar_gz_safe(archive_path, root / f"out-{label}")

    def test_tar_good_extracts_and_marks_binary(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive_path = root / "pkg.tar.gz"
            with tarfile.open(archive_path, "w:gz") as archive:
                info = _tar_info("pkg/bin/yom", 3)
                archive.addfile(info, io.BytesIO(b"bin"))
                info = _tar_info("pkg/VERSION", 3)
                archive.addfile(info, io.BytesIO(b"0.1.0\n"))
            installed.extract_tar_gz_safe(archive_path, root / "out")
            target = root / "out" / "pkg" / "bin" / "yom"
            self.assertEqual(target.read_bytes(), b"bin")
            if os.name == "posix":
                self.assertTrue(target.stat().st_mode & 0o100)

    def test_member_validation(self):
        for unsafe in ("../x", "/abs", r"C:\win", "a/../../b", ""):
            with self.assertRaises(ValueError, msg=unsafe):
                installed.validate_member_name(unsafe)
        installed.validate_member_name("a/b/c.txt")


def _tar_info(name: str, size: int = 1) -> tarfile.TarInfo:
    info = tarfile.TarInfo(name)
    info.size = size
    info.mode = 0o644
    return info


def _tar_link(name: str, target: str) -> tarfile.TarInfo:
    info = tarfile.TarInfo(name)
    info.type = tarfile.SYMTYPE
    info.linkname = target
    return info


class ProbeVsixTests(unittest.TestCase):
    def test_build_probe_vsix(self):
        source = (
            Path(__file__).resolve().parents[3]
            / "editors" / "vscode" / "tests" / "installed" / "qualification"
        )
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "probe.vsix"
            info = installed.build_probe_vsix(source, output)
            self.assertEqual(info["name"], "yom-installed-qualification-probe")
            self.assertEqual(info["sha256"], installed.early.sha256_file(output))
            with zipfile.ZipFile(output) as archive:
                names = archive.namelist()
                self.assertIn("extension/package.json", names)
                self.assertIn("extension/extension.js", names)
                self.assertIn("extension.vsixmanifest", names)
                manifest = archive.read("extension.vsixmanifest").decode("utf-8")
                self.assertIn('Id="yom-installed-qualification-probe"', manifest)
                script = archive.read("extension/extension.js").decode("utf-8")
                self.assertIn("onStartupFinished", (source / "package.json").read_text(encoding="utf-8"))
                self.assertNotIn("--extensionDevelopmentPath=", script)
                self.assertNotIn("--extensionTestsPath=", script)
                self.assertNotIn("shell: true", script)
                self.assertNotIn("shell:true", script)
            # Deterministic bytes for a rebuild.
            again = Path(tmp) / "probe2.vsix"
            installed.build_probe_vsix(source, again)
            self.assertEqual(output.read_bytes(), again.read_bytes())


class ClassificationTests(unittest.TestCase):
    def test_installed_identity(self):
        self.assertTrue(installed.installed_identity_ok(_facts(), "0.1.1"))
        checkout = _facts()
        checkout["yomExtension"] = {
            "id": "yom-language.yom",
            "version": "0.1.1",
            "extensionPath": r"C:\repo\editors\vscode",
        }
        self.assertFalse(installed.installed_identity_ok(checkout, "0.1.1"))
        wrong_version = copy.deepcopy(_facts())
        wrong_version["yomExtension"]["version"] = "0.1.0"
        self.assertFalse(installed.installed_identity_ok(wrong_version, "0.1.1"))

    def test_full_exercise_positive_and_negatives(self):
        self.assertEqual(installed.full_exercise_reasons(_full_facts(), _full_harness(), "0.1.1"), [])
        for key, value in (("skipped", False), ("diagnostics", []),
                           ("invocationsSince", [["yom", "run", "bad.yom"]])):
            live = _full_facts()
            live["liveSave"][key] = value
            self.assertTrue(installed.full_exercise_reasons(live, _full_harness(), "0.1.1"))

        spilled = copy.deepcopy(_full_facts())
        spilled["saveCheck"]["invocationsSince"] = [["yom", "run", "bad.yom"]]
        self.assertIn(
            "save phase invoked something other than check (implicit run/build/test?)",
            installed.full_exercise_reasons(spilled, _full_harness(), "0.1.1"),
        )

        bad_span = copy.deepcopy(_full_facts())
        bad_span["badCheck"]["diagnostics"][0]["endCharacter"] = 19
        self.assertTrue(installed.full_exercise_reasons(bad_span, _full_harness(), "0.1.1"))

        dev_shell = _full_harness()
        dev_shell["envInitial"] = {"host": "windows", "clOnPath": True, "includePresent": False, "libPresent": False}
        self.assertTrue(installed.full_exercise_reasons(_full_facts(), dev_shell, "0.1.1"))

        no_direct = _full_harness()
        no_direct["builtDirectRun"] = {"exitCode": 1, "stdout": ""}
        self.assertTrue(installed.full_exercise_reasons(_full_facts(), no_direct, "0.1.1"))

        missing_core = copy.deepcopy(_full_facts())
        missing_core["coreExamples"] = missing_core["coreExamples"][:-1]
        self.assertTrue(installed.full_exercise_reasons(missing_core, _full_harness(), "0.1.1"))

    def test_stale_override_missing(self):
        stale = _facts(processPathHasYomBin=False, staleCheck=_clean())
        self.assertEqual(
            installed.scenario_reasons("installed-stale-path", stale, {"host": "windows"}, "0.1.1"), []
        )
        stale_bad = copy.deepcopy(stale)
        stale_bad["processPathHasYomBin"] = True
        self.assertTrue(installed.scenario_reasons("installed-stale-path", stale_bad, {"host": "windows"}, "0.1.1"))

        override = _facts(
            processPathHasYomBin=False,
            overrideCheck=_clean(),
            cliPath={"globalValue": None, "machineValue": r"C:\work\override install with spaces\bin\yom.exe"},
        )
        harness = {"host": "windows", "expectedOverrideCliPath": r"C:\work\override install with spaces\bin\yom.exe"}
        self.assertEqual(installed.scenario_reasons("installed-valid-override", override, harness, "0.1.1"), [])
        wrong = copy.deepcopy(override)
        wrong["cliPath"]["machineValue"] = r"C:\elsewhere\yom.exe"
        self.assertTrue(installed.scenario_reasons("installed-valid-override", wrong, harness, "0.1.1"))

        missing = _facts(processPathHasYomBin=False, missingCheck=_cancelled())
        self.assertEqual(
            installed.scenario_reasons("installed-missing-cli", missing, {"host": "windows"}, "0.1.1"), []
        )
        succeeded = copy.deepcopy(missing)
        succeeded["missingCheck"] = _clean()
        self.assertTrue(installed.scenario_reasons("installed-missing-cli", succeeded, {"host": "windows"}, "0.1.1"))

    def test_incomplete_check_is_not_success(self):
        for invalid in ({"error": "command threw"}, {"timedOut": True}, {"timedOut": None}, {"diagnostics": None}):
            self.assertFalse(installed.command_cancelled_clean({**_cancelled(), **invalid}))
        for invalid in ({"error": "command threw"}, {"cancelled": None}, {"resultDiagnostics": None},
                        {"timedOut": True}, {"diagnostics": None}):
            self.assertFalse(installed.command_clean({**_clean(), **invalid}))

    def test_missing_linker_contract(self):
        def linker_failed():
            return {"attempted": True, "cancelled": False, "exitCode": 1, "stdout": "", "stderr": "error[E0106]: no linker", "diagnostics": []}

        facts = _facts(
            checkBefore=_clean(),
            run=linker_failed(),
            build={**linker_failed(), "outputPath": r"C:\work\target\hello.exe", "artifactExists": False},
            test=linker_failed(),
            checkAfter=_clean(),
        )
        self.assertEqual(installed.missing_linker_reasons(facts, "0.1.1"), [])

        for action in ("run", "test"):
            unexpected = copy.deepcopy(facts)
            unexpected[action].update(exitCode=0, stdout="Yom\nYom\nYom\naddition", stderr="")
            self.assertTrue(installed.missing_linker_reasons(unexpected, "0.1.1"))

        leftover = copy.deepcopy(facts)
        leftover["build"]["artifactExists"] = True
        self.assertTrue(installed.missing_linker_reasons(leftover, "0.1.1"))

        dirty = copy.deepcopy(facts)
        dirty["build"]["diagnostics"] = [{"code": "E0106"}]
        self.assertTrue(installed.missing_linker_reasons(dirty, "0.1.1"))

        no_recovery = copy.deepcopy(facts)
        no_recovery["checkAfter"] = _cancelled()
        self.assertTrue(installed.missing_linker_reasons(no_recovery, "0.1.1"))

    def test_untrusted_and_save_failure(self):
        untrusted = _facts(
            isTrusted=False,
            check=_cancelled(),
            run=_cancelled(),
        )
        self.assertEqual(
            installed.scenario_reasons("installed-untrusted", untrusted, {"host": "linux"}, "0.1.1"), []
        )
        trusted = copy.deepcopy(untrusted)
        trusted["isTrusted"] = True
        self.assertTrue(installed.scenario_reasons("installed-untrusted", trusted, {"host": "linux"}, "0.1.1"))

        attempts = {
            kind: {
                "attempted": True,
                "cancelled": True,
                "timedOut": False,
                "diagnostics": [],
                "stillDirty": True,
                "diskUnchanged": True,
            }
            for kind in ("check", "run", "build", "test")
        }
        save_facts = _facts(attempts=attempts, diskUnchanged=True, stillDirty=True, diagnostics=[])
        self.assertEqual(
            installed.scenario_reasons("installed-save-failure", save_facts, {"host": "windows"}, "0.1.1"), []
        )
        saved_anyway = copy.deepcopy(save_facts)
        saved_anyway["attempts"]["run"]["diskUnchanged"] = False
        self.assertTrue(installed.scenario_reasons("installed-save-failure", saved_anyway, {"host": "windows"}, "0.1.1"))

    def test_uninstall_classifier(self):
        facts = {
            "before": _facts(check=_clean()),
            "afterUninstall": {
                "yomExtensionPresent": False,
                "languageId": "plaintext",
                "yomCommands": [] ,
            },
            "afterReinstall": _facts(check=_clean()),
        }
        harness = {"uninstall": {"exitCode": 0}}
        self.assertEqual(installed.classify_uninstall(facts, harness, "0.1.1"), [])
        still_yom = copy.deepcopy(facts)
        still_yom["afterUninstall"]["languageId"] = "yom"
        self.assertTrue(installed.classify_uninstall(still_yom, harness, "0.1.1"))

    def test_theme_requires_screenshot(self):
        facts = _facts(colorTheme=installed.THEME_LIGHT, themeFile={"languageId": "yom"})
        harness = {"screenshot": {"captured": True, "sha256": "a" * 64, "sizeBytes": 10}}
        self.assertEqual(
            installed.scenario_reasons("installed-theme-light", facts, harness, "0.1.1"), []
        )
        no_shot = {"screenshot": {"captured": False, "error": "import missing"}}
        reasons = installed.scenario_reasons("installed-theme-light", facts, no_shot, "0.1.1")
        self.assertTrue(any("screenshot capture unavailable" in r for r in reasons))


class CompareTests(unittest.TestCase):
    def _state(self, host, sha="a" * 40):
        wanted = installed.SCENARIO_IDS_WINDOWS if host == "windows" else installed.SCENARIO_IDS_LINUX
        scenarios = []
        for scenario_id in wanted:
            entry = {
                "id": scenario_id,
                "status": "observed",
                "classification": "pass",
                "durationMs": 1,
                "coldWarm": "warm",
                "observedSummary": "ok",
                "launch": {},
            }
            if scenario_id.startswith("installed-theme"):
                entry["launch"] = {
                    "screenshot": {
                        "captured": True,
                        "fileName": f"{scenario_id}.png",
                        "sha256": "b" * 64,
                        "sizeBytes": 3,
                    }
                }
            scenarios.append(entry)
        return {
            "sourceSha": sha,
            "expectedVersion": "0.1.0-alpha.2",
            "summary": {"status": "pass", "failureScenarios": [], "scenarios": []},
            "workflow": {"runUrl": "https://example/run/1", "runId": "1", "jobSlug": f"installed-{host}"},
            "vscode": {"version": "1.151.1"},
            "candidate": {
                "identity": {
                    "sourceSha": sha,
                    "vsixSha256": "c" * 64,
                    "cliVersion": "0.1.0-alpha.2",
                    "vsixVersion": "0.1.1",
                }
            },
            "scenarios": scenarios,
        }

    def test_compare_pass_and_mismatches(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            paths = {}
            for host in ("linux", "windows"):
                obs = root / host / "observations.json"
                obs.parent.mkdir(parents=True)
                (obs.parent / "screenshots").mkdir()
                paths[host] = obs
            # Rewrite theme hashes to match tiny PNG files we create.
            for host in ("linux", "windows"):
                state = self._state(host)
                for entry in state["scenarios"]:
                    if entry["id"].startswith("installed-theme"):
                        png = paths[host].parent / "screenshots" / f"{entry['id']}.png"
                        png.write_bytes(b"\x89PNG\r\n\x1a\n")
                        entry["launch"]["screenshot"]["sha256"] = _sha(png.read_bytes())
                paths[host].write_text(json.dumps(state), encoding="utf-8")
            report, ok = installed.compare_observations(paths["linux"], paths["windows"])
            self.assertTrue(ok, report["reasons"])
            self.assertEqual(report["identity"]["vsixSha256"]["linux"], "c" * 64)

            original = paths["windows"].read_text(encoding="utf-8")
            incomplete = json.loads(original)
            for entry in incomplete["scenarios"]:
                if entry["id"] == "installed-theme-dark":
                    del entry["launch"]["screenshot"]["sha256"]
            paths["windows"].write_text(json.dumps(incomplete), encoding="utf-8")
            report, ok = installed.compare_observations(paths["linux"], paths["windows"])
            self.assertFalse(ok)
            self.assertTrue(any("no screenshot SHA-256" in r for r in report["reasons"]))
            paths["windows"].write_text(original, encoding="utf-8")

            other = json.loads(paths["windows"].read_text(encoding="utf-8"))
            other["candidate"]["identity"]["vsixSha256"] = "d" * 64
            paths["windows"].write_text(json.dumps(other), encoding="utf-8")
            report, ok = installed.compare_observations(paths["linux"], paths["windows"])
            self.assertFalse(ok)
            self.assertTrue(any("vsixSha256" in r for r in report["reasons"]))

    def test_compare_missing_file_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            report, ok = installed.compare_observations(Path(tmp) / "nope.json", Path(tmp) / "nope2.json")
            self.assertFalse(ok)
            self.assertTrue(report["reasons"])


class ArgParseTests(unittest.TestCase):
    def test_code_cli_layout(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            binary = root / "Code.exe"
            for revision in ("5333c1dd67", "other"):
                cli = root / revision / "resources/app/out/cli.js"
                cli.parent.mkdir(parents=True)
                cli.touch()
                if revision == "5333c1dd67":
                    self.assertEqual(installed.resolve_code_cli(binary), cli)
            with self.assertRaises(ValueError):
                installed.resolve_code_cli(binary)
            direct = root / "resources/app/out/cli.js"
            direct.parent.mkdir(parents=True)
            direct.touch()
            self.assertEqual(installed.resolve_code_cli(binary), direct)

    def test_run_args_validation(self):
        parser = installed.build_parser()
        base = [
            "run", "--host", "linux", "--code-executable", "code",
            "--vsix-path", "yom-0.1.1.vsix", "--vsix-sha256", "a" * 64,
            "--cli-archive", "yom-v0.1.0-linux-x86_64.tar.gz", "--cli-sha256", "b" * 64,
            "--expected-version", "0.1.0", "--source-sha", "c" * 40,
            "--work-dir", "work", "--output", "out.json",
        ]
        args = parser.parse_args(base)
        self.assertEqual(args.host, "linux")
        installed.validate_run_args(args, parser)
        bad_hash = [*base, "--vsix-sha256", "bad"]
        with self.assertRaises(SystemExit):
            installed.validate_run_args(parser.parse_args(bad_hash), parser)
        bad_version = [value if value != "0.1.0" else "not-a-version" for value in base]
        with self.assertRaises(SystemExit):
            installed.validate_run_args(parser.parse_args(bad_version), parser)
        bad_timeout = [*base, "--launch-timeout-seconds", "10"]
        with self.assertRaises(SystemExit):
            installed.validate_run_args(parser.parse_args(bad_timeout), parser)

    def test_fetch_args_required(self):
        parser = installed.build_parser()
        args = parser.parse_args(
            ["fetch", "--cli-run-id", "123", "--vsix-run-id", "456", "--expected-sha", "a" * 40,
             "--platform", "linux-x86_64", "--dest", "d", "--manifest", "m.json"]
        )
        self.assertEqual(args.cli_run_id, "123")

    def test_windows_capture_script(self):
        script = installed.windows_capture_script()
        self.assertIn("CopyFromScreen", script)
        self.assertIn("ImageFormat]::Png", script)
        self.assertTrue(installed.is_png_bytes(b"\x89PNG\r\n\x1a\nrest"))
        self.assertFalse(installed.is_png_bytes(b"not a png"))


if __name__ == "__main__":
    unittest.main()
