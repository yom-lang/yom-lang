"""Check the seven independent Alpha 4 readability predictions on a built CLI."""

import re
import subprocess
import sys
import tempfile
from pathlib import Path


PREDICTIONS = {
    "calculator": ("operation = 9", "operation = 2",
                   [("code: 9", "code: 2"), ("Error: unknown operation", "14")]),
    "bank_account": ("deposit(2500)", "deposit(1000)",
                     [("15000", "13500"), ("11000", "9500")]),
    "student_grades": ("score >= 80", "score >= 85", [("Ben\n82\nB", "Ben\n82\nC")]),
    "inventory_tracker": ("restock(7)", "restock(4)",
                          [("Backpack\n10", "Backpack\n7"), ("units: 70", "units: 67"),
                           ("59740", "44743")]),
    "shopping_cart": ("promo_discount_cents = 200", "promo_discount_cents = 300",
                      [(": 200\n", ": 300\n"), (": 83\n", ": 75\n"), ("1131", "1023")]),
    "sorting_searching": ("42, 17, 88", "42, 19, 88", [("\n17\n", "\n19\n")]),
    "loan_repayment": ("rate_bps = 850", "rate_bps = 1000",
                       [(": 850\n", ": 1000\n"), (": 8500\n", ": 10000\n"),
                        ("102000", "120000"), ("1302000", "1320000"), ("108500", "110000")]),
}


def main(cli):
    core = Path(__file__).resolve().parents[2] / "examples/core"
    guide = (core / "README.md").read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory() as work:
        for name, (before, after, edits) in PREDICTIONS.items():
            section = guide.split(f". {name}.yom\n", 1)[1].split("\n## ", 1)[0]
            expected = re.findall(r"```text\n(.*?)```", section, re.S)[1]
            source = (core / f"{name}.yom").read_text(encoding="utf-8")
            if source.count(before) != 1:
                raise ValueError(f"{name}: ambiguous edit {before}")
            variant = Path(work) / f"{name}.yom"
            variant.write_text(source.replace(before, after), encoding="utf-8")
            for old, new in edits:
                if old not in expected:
                    raise ValueError(f"{name}: missing prediction {old!r}")
                expected = expected.replace(old, new)
            actual = subprocess.check_output([cli, "run", str(variant)], text=True)
            if actual != expected:
                raise ValueError(f"{name}: expected {expected!r}, got {actual!r}")
            print(f"{name}: matched")


if __name__ == "__main__":
    main(sys.argv[1])
