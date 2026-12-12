"""ops/ci/ci-minutes/ci-minutes.py samples merged pull requests evenly over
the whole window: one from the middle of each of k equal slices, the first
slice and the last included."""
import importlib.util
import pathlib
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parents[1] / "ops/ci/ci-minutes/ci-minutes.py"


def load():
    spec = importlib.util.spec_from_file_location("ci_minutes", SCRIPT)
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


class Evenly(unittest.TestCase):
    def test_the_sample_spans_the_whole_window(self):
        m = load()
        for n, k in [(93, 20), (93, 40), (708, 40), (1202, 50), (5, 2), (41, 40)]:
            items = list(range(n))
            got = m.evenly(items, k)
            with self.subTest(n=n, k=k):
                self.assertEqual(len(got), k)
                self.assertEqual(len(set(got)), k)
                self.assertEqual(got, sorted(got))
                # the middle of the first slice and of the last
                self.assertLess(got[0], n / k)
                self.assertGreaterEqual(got[-1], n - n / k)
                gaps = [b - a for a, b in zip(got, got[1:])]
                self.assertLessEqual(max(gaps) - min(gaps), 1)

    def test_93_pull_requests_20_sampled_reaches_the_last_14(self):
        # The sampler this replaces took indices 2, 6, ..., 78 and none of 79 to 92.
        got = load().evenly(list(range(93)), 20)
        self.assertTrue([i for i in got if i >= 79])

    def test_a_sample_as_large_as_the_window_takes_all_of_it(self):
        m = load()
        self.assertEqual(m.evenly([3, 1, 2], 3), [3, 1, 2])
        self.assertEqual(m.evenly([3, 1, 2], 10), [3, 1, 2])
        self.assertEqual(m.evenly([], 5), [])


if __name__ == "__main__":
    unittest.main()
