"""Linux-only allocation diagnostic. Run from the repository root via rbuild."""

import os
from pathlib import Path
import subprocess
import tempfile

PROBE = r"""
#include <stdint.h>
#include <stdio.h>
#include <inttypes.h>
extern int64_t yom_alloc_count(void), yom_free_count(void);
extern void __real_yom_check_leaks(void);
extern void *__real_yom_alloc(uint64_t, uint64_t, int64_t, int64_t);
static uint64_t counts[512];
static uint64_t clones[512];
extern void *__real_yom_clone_value(const void *, const uint8_t *, int64_t, int64_t);
void *__wrap_yom_clone_value(const void *ptr, const uint8_t *desc, int64_t line, int64_t col) {
    int64_t before = yom_alloc_count();
    void *copy = __real_yom_clone_value(ptr, desc, line, col);
    clones[line > 0 && line < 512 ? line : 0] += yom_alloc_count() - before;
    return copy;
}
void *__wrap_yom_alloc(uint64_t size, uint64_t align, int64_t line, int64_t col) {
    counts[line > 0 && line < 512 ? line : 0]++;
    return __real_yom_alloc(size, align, line, col);
}
void __wrap_yom_check_leaks(void) {
    __real_yom_check_leaks();
    fprintf(stderr, "%" PRId64 " %" PRId64, yom_alloc_count(), yom_free_count());
    for (int i = 0; i < 512; ++i)
        if (counts[i]) fprintf(stderr, " %d:%" PRIu64, i, counts[i]);
    fprintf(stderr, " clone allocations:");
    for (int i = 0; i < 512; ++i)
        if (clones[i]) fprintf(stderr, " %d:%" PRIu64, i, clones[i]);
    fputc('\n', stderr);
}
"""

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    (root / "probe.c").write_text(PROBE)
    link = root / "link"
    link.write_text('#!/bin/sh\nexec cc "$@" "$(dirname "$0")/probe.c" '
                    '-Wl,--wrap=yom_alloc,--wrap=yom_check_leaks,--wrap=yom_clone_value\n')
    link.chmod(0o700)
    for mode in ("base", "dispatch", "produce", "both"):
        exe = root / f"suite-{mode}"
        subprocess.run(["target/release/yom", "build", "benchmarks/workloads/yom/suite.yom",
                        "-o", exe], check=True, env=dict(
                            os.environ, YOM_CC=str(link), YOM_EXPERIMENT_TRANSFER=mode))
        overhead = None
        for case, n, answer in [(1, 10, 55), (1, 32, 2178309), (8, 2, 5),
                                (8, 10, 54), (8, 100000, 4139640)]:
            run = subprocess.run([exe], input=f"{case}\n{n}\n", text=True,
                                 capture_output=True, check=True, timeout=30)
            alloc, free, *_ = run.stderr.split()
            if alloc != free or run.stdout != f"{answer}\n":
                raise SystemExit(f"unexpected output: {run}")
            clones = sum(int(item.split(":")[1]) for item in
                         run.stderr.split("clone allocations:")[1].split())
            if overhead is None:
                overhead = int(alloc), clones
            iterations = n if case == 8 else 0
            errors = (iterations + 4) // 5
            direct = 2 * iterations + errors
            expected_clones = 0
            if mode in ("base", "dispatch"):
                expected_clones += direct  # return values and nested errors
            if mode in ("base", "produce"):
                expected_clones += 2 * (iterations + errors)  # ? and match
            observed = int(alloc) - overhead[0], clones - overhead[1]
            if observed != (direct + expected_clones, expected_clones):
                raise SystemExit(f"{mode} case={case} n={n}: unexpected allocation deltas {observed}")
            print(mode, case, n, run.stderr.strip())
