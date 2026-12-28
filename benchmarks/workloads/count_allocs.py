"""Linux-only Result allocation regression; run from the repository root."""

import os
from pathlib import Path
import subprocess
import tempfile


PROBE = r"""
#include <inttypes.h>
#include <stdio.h>
extern int64_t yom_alloc_count(void), yom_free_count(void);
extern void __real_yom_check_leaks(void);
extern void *__real_yom_clone_value(const void *, const uint8_t *, int64_t, int64_t);
static int64_t clone_allocs;

void *__wrap_yom_clone_value(const void *ptr, const uint8_t *desc, int64_t line, int64_t col) {
    int64_t before = yom_alloc_count();
    void *copy = __real_yom_clone_value(ptr, desc, line, col);
    clone_allocs += yom_alloc_count() - before;
    return copy;
}

void __wrap_yom_check_leaks(void) {
    __real_yom_check_leaks();
    fprintf(stderr, "%" PRId64 " %" PRId64 " %" PRId64 "\n",
            yom_alloc_count(), yom_free_count(), clone_allocs);
}
"""


def measure(exe, case, count, answer):
    run = subprocess.run([exe], input=f"{case}\n{count}\n", text=True,
                         capture_output=True, check=True, timeout=30)
    allocated, freed, cloned = map(int, run.stderr.split())
    if allocated != freed or run.stdout != f"{answer}\n":
        raise SystemExit(f"unexpected result: {run}")
    print(f"case={case} n={count} alloc={allocated} free={freed} clone_alloc={cloned}")
    return allocated, cloned


def main():
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "probe.c").write_text(PROBE)
        link = root / "link"
        link.write_text('#!/bin/sh\nexec cc "$@" "$(dirname "$0")/probe.c" '
                        '-Wl,--wrap=yom_check_leaks,--wrap=yom_clone_value\n')
        link.chmod(0o700)
        exe = root / "suite"
        subprocess.run(["target/release/yom", "build", "benchmarks/workloads/yom/suite.yom",
                        "-o", exe], check=True, env=dict(os.environ, YOM_CC=str(link)))
        overhead, startup_clones = measure(exe, 1, 10, 55)
        for count, answer in [(2, 5), (10, 54), (100000, 4139640)]:
            allocated, cloned = measure(exe, 8, count, answer)
            direct = 2 * count + (count + 4) // 5
            if allocated - overhead != direct or cloned != startup_clones:
                raise SystemExit(f"expected {direct} loop allocations and zero clone allocations")


if __name__ == "__main__":
    main()
