"""Exercise the real baseline twice and ensure independent faults fail closed."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

# The remote runner mounts a synced source tree; root-owned caches block resync.
sys.dont_write_bytecode = True
import check


class Audit(unittest.TestCase):
    def test_reproducible(self):
        with tempfile.TemporaryDirectory() as first, tempfile.TemporaryDirectory() as second:
            report = check.report(parent=first)
            self.assertEqual(report, check.report(parent=second))
            rows = json.loads(report)["cases"]
            self.assertEqual(len(rows), 31)
            self.assertEqual([row["id"] for row in rows], check.IDS)

    def test_invalid_selection(self):
        for args in ([], ["--order", "F99"]):
            with self.subTest(args=args):
                proc = subprocess.run([sys.executable, check.__file__, *args],
                                      capture_output=True, timeout=15)
                self.assertEqual(proc.returncode, 2)
                self.assertFalse(proc.stdout)

    def test_timeout(self):
        with patch.object(subprocess, "run", side_effect=subprocess.TimeoutExpired("yom", 15)):
            with self.assertRaisesRegex(ValueError, "u8-int: .*timed out"):
                check.report()

    def test_mutations(self):
        for file, change, error in (
            ("metadata", lambda d: d["cases"].pop("binary"), "inventory"),
            ("metadata", lambda d: d.update(version=0), "stale"),
            ("metadata", lambda d: d["cases"]["keyword"].update(skip=True), "metadata"),
            ("expected", lambda d: d["cases"]["image"].update(stdout_hex="00"), "baseline"),
            ("sources", lambda d: d["cases"]["generic"].update(app="x"), "historical"),
        ):
            with self.subTest(error=error), tempfile.TemporaryDirectory() as tmp:
                folder = shutil.copytree(check.CASES, Path(tmp) / "cases")
                path = folder / f"{file}.json"
                doc = json.loads(path.read_bytes())
                change(doc)
                path.write_bytes(check.canonical(doc))
                with self.assertRaisesRegex(ValueError, error):
                    check.report(folder)


if __name__ == "__main__":
    unittest.main()
