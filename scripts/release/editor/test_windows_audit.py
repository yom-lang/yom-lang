import copy
import os
from pathlib import Path
import unittest

import windows_audit as audit


def _launch(facts):
    return {
        "observation": {"status": "complete", "facts": facts},
        "timedOut": False,
        "durationMs": 1,
        "logName": "launch.log",
        "runnerObservationName": "launch.json",
    }


def _facts(**overrides):
    facts = {
        "languageId": "yom",
        "yomExtensionPresent": True,
        "yomCommands": ["yom.check", "yom.run"],
        "processPathHasYomBin": False,
        "helloCheck": {"attempted": True, "cancelled": False, "diagnostics": [],
                       "parseError": False, "resultDiagnostics": 0},
        "helloRun": {"attempted": False, "cancelled": False, "stdout": None},
        "isTrusted": True,
        "cliPath": {"globalValue": None, "machineValue": None},
    }
    facts.update(overrides)
    return facts


class AuditTests(unittest.TestCase):
    def test_launch_timeout(self):
        args = ["--work-dir", "work", "--output", "observations.json"]
        self.assertEqual(audit.parse_args(args).launch_timeout_seconds, audit.LAUNCH_TIMEOUT_SECONDS)
        self.assertEqual(audit.parse_args(args + ["--launch-timeout-seconds", "30"]).launch_timeout_seconds, 30)
        with self.assertRaises(SystemExit) as failure:
            audit.parse_args(args + ["--launch-timeout-seconds", "29"])
        self.assertEqual(failure.exception.code, 2)

    def test_restart_preserves_tools_and_requires_user_install(self):
        yom = Path("Programs") / "Yom" / "bin"
        old = os.pathsep.join(["System32", "Tools", str(yom)])
        stale = audit.path_without_dir(old, yom)
        self.assertEqual(audit.path_entries(stale), ["System32", "Tools"])
        user = os.pathsep.join(["Tools", str(yom), str(yom)])
        self.assertEqual(audit.path_with_dir_from_user(stale, user, yom), (old, True))
        self.assertEqual(audit.path_with_dir_from_user(stale, "", yom), (stale, False))

    def test_mode_defaults_to_audit(self):
        base = ["--work-dir", "work", "--output", "observations.json"]
        self.assertEqual(audit.parse_args(base).mode, "audit")
        self.assertEqual(audit.parse_args(base + ["--mode", "discovery"]).mode, "discovery")
        with self.assertRaises(SystemExit) as failure:
            audit.parse_args(base + ["--mode", "bogus"])
        self.assertEqual(failure.exception.code, 2)


class DiscoveryClassifyTests(unittest.TestCase):
    def classify(self, kind, facts, expected_cli_path=None):
        scenario = audit.base_scenario(f"development-{kind}", "development", "stale")
        scenario["kind"] = kind
        scenario["expectedCliPath"] = expected_cli_path
        audit.classify_discovery(scenario, _launch(facts))
        return scenario["classification"]

    def test_stale_must_succeed(self):
        self.assertEqual(self.classify("stale", _facts()), "pass")
        self.assertEqual(self.classify("stale", _facts(processPathHasYomBin=True)), "unexpected-failure")
        incomplete = _facts(helloCheck={"attempted": True, "diagnostics": []})
        self.assertEqual(self.classify("stale", incomplete), "unexpected-failure")
        cancelled = _facts(
            helloCheck={"attempted": True, "cancelled": True, "diagnostics": []}
        )
        self.assertEqual(self.classify("stale", cancelled), "unexpected-failure")

    def test_override_scenarios(self):
        override = r"C:\some dir\yom.exe"
        valid = _facts(cliPath={"globalValue": None, "machineValue": override})
        self.assertEqual(self.classify("valid-override", valid, override), "pass")
        cancelled = _facts(
            helloCheck={"attempted": True, "cancelled": True, "diagnostics": []},
            cliPath={"globalValue": None, "machineValue": override},
        )
        self.assertEqual(
            self.classify("invalid-override", cancelled, override), "pass"
        )
        # A clean check means a fallback CLI ran despite the invalid
        # override: that must fail strict classification.
        fallen_back = _facts(
            cliPath={"globalValue": None, "machineValue": override}
        )
        self.assertEqual(
            self.classify("invalid-override", fallen_back, override),
            "unexpected-failure",
        )
        self.assertEqual(self.classify("missing-cli", cancelled), "pass")

    def test_untrusted_refuses_check_and_run(self):
        facts = _facts(
            isTrusted=False,
            helloCheck={"attempted": True, "cancelled": True, "diagnostics": []},
            helloRun={"attempted": True, "cancelled": True, "stdout": None},
        )
        self.assertEqual(self.classify("untrusted", facts), "pass")
        trusted = copy.deepcopy(facts)
        trusted["isTrusted"] = True
        self.assertEqual(self.classify("untrusted", trusted), "unexpected-failure")
