"""Exact signals for comparable, independent paired jobs (F01-04A)."""
from fractions import Fraction


def summarize(pairs):
    """Return median, nearest-rank p95 and raw MAD, or None for a bad job."""
    if not isinstance(pairs, list) or len(pairs) != 21:
        return None
    ratios = []
    for row in pairs:
        if not isinstance(row, tuple) or len(row) != 2:
            return None
        if any(type(value) is not int or value <= 0 for value in row):
            return None
        baseline, candidate = row
        ratios.append(Fraction(candidate, baseline))
    ratios.sort()
    median = ratios[10]
    mad = sorted(abs(ratio - median) for ratio in ratios)[10]
    return median, ratios[19], mad


def compare(metric, first, second):
    """Classify one metric; job identity and comparability are caller checks."""
    if metric not in ("time", "peak"):
        raise ValueError("expected 'time' or 'peak'")
    jobs = summarize(first), summarize(second)
    if any(job is None or job[2] > Fraction(1, 20) for job in jobs):
        return "inconclusive"

    # Time gates median and p95; peak gates only median.
    count = 2 if metric == "time" else 1
    limit = Fraction(11, 10)
    signal = "clear"
    for left, right in zip(jobs[0][:count], jobs[1][:count]):
        if left > limit and right > limit:
            return "investigate"
        if left > limit or right > limit:
            signal = "inconclusive"
    return signal
