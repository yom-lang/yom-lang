"""Frozen F01-04A arithmetic vectors; no clock or process measurements."""
from fractions import Fraction
import unittest

from yni_stats import compare, summarize


class PairedStatistics(unittest.TestCase):
    def test_ranks_and_noise_boundary(self):
        rows = [(100, 89 + i) for i in range(1, 22)]
        expected = Fraction(1), Fraction(109, 100), Fraction(1, 20)
        for job in (rows, rows[::-1]):
            result = summarize(job)
            self.assertEqual(result, expected)
            self.assertTrue(all(isinstance(v, Fraction) for v in result))
        self.assertEqual(compare("time", rows, rows[::-1]), "clear")
        peaks = [(4096, 4096)] * 21
        self.assertEqual(summarize(peaks), (1, 1, 0))
        self.assertEqual(compare("peak", peaks, peaks), "clear")

    def test_replication_and_tail(self):
        doubled = [(100, 200)] * 21
        steady = [(100, 100)] * 21
        tail = steady[:19] + [(100, 111)] * 2
        self.assertEqual(summarize(doubled), (2, 2, 0))
        self.assertEqual(summarize(tail), (1, Fraction(111, 100), 0))
        for metric in ("time", "peak"):
            self.assertEqual(compare(metric, doubled, doubled), "investigate")
            self.assertEqual(compare(metric, doubled, steady), "inconclusive")
            self.assertEqual(compare(metric, steady, doubled), "inconclusive")
        self.assertEqual(compare("time", tail, tail), "investigate")
        self.assertEqual(compare("time", doubled, tail), "investigate")
        self.assertEqual(compare("peak", tail, tail), "clear")

    def test_exact_threshold_and_noise_precedence(self):
        boundary = [(100, 110)] * 21
        above = [(10 * 10**18, 11 * 10**18 + 1)] * 21
        noisy = [(100, 88 + 2 * i) for i in range(1, 22)]
        self.assertEqual(summarize(noisy), (Fraction(11, 10), Fraction(32, 25),
                                            Fraction(1, 10)))
        for metric in ("time", "peak"):
            self.assertEqual(compare(metric, boundary, boundary), "clear")
            self.assertEqual(compare(metric, above, above), "investigate")
            self.assertEqual(compare(metric, noisy, above), "inconclusive")
            self.assertEqual(compare(metric, above, noisy), "inconclusive")

    def test_invalid_jobs(self):
        good = [(1, 1)] * 21
        invalid = [None, tuple(good), good[:-1], good + [(1, 1)]]
        bad_rows = [[1, 1], None, (1,), (1, 1, 1)]
        for value in (True, 1.0, None, 0, -1):
            bad_rows.extend([(value, 1), (1, value)])
        invalid.extend(good[:-1] + [row] for row in bad_rows)
        for job in invalid:
            with self.subTest(job=job):
                self.assertIsNone(summarize(job))
                self.assertEqual(compare("time", job, good), "inconclusive")
                self.assertEqual(compare("peak", good, job), "inconclusive")
        with self.assertRaises(ValueError):
            compare("size", None, None)


if __name__ == "__main__":
    unittest.main()
