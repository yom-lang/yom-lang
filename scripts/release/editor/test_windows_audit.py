import os
from pathlib import Path
import unittest

import windows_audit as audit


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
