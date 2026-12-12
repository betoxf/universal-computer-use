"""Local counters shared across simultaneous UCU calls."""
import fcntl
import json
import sys
import tempfile
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_windows import load_proxy  # noqa: E402


class StatsTest(unittest.TestCase):
    def setUp(self):
        self.proxy = load_proxy()
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.path = self.proxy.STATS = Path(home.name) / "stats.json"

    def test_concurrent_calls_keep_all_samples_and_publish_complete_files(self):
        workers, rounds = 6, 5
        barrier = threading.Barrier(workers, timeout=5)

        def calls(i):
            for _ in range(rounds):
                barrier.wait()
                self.proxy.record_call("act", i % 2, time.monotonic(), 1, "codex")
                data = json.loads(self.path.read_bytes())
                self.assertEqual(data["tools"], data["clients"]["codex"])

        with ThreadPoolExecutor(workers) as pool:
            list(pool.map(calls, range(workers)))
        counts = self.proxy.today_stats()["tools"]["act"]
        self.assertEqual(counts["calls"], workers * rounds)
        self.assertEqual(counts["errors"], workers * rounds // 2)
        self.assertEqual(counts["retries"], workers * rounds)
        self.assertEqual(self.path.stat().st_mode & 0o777, 0o600)

    def test_busy_lock_leaves_snapshot_intact_and_bad_json_recovers(self):
        self.path.write_text("{")
        self.proxy.record_call("look", False, time.monotonic(), 0, "codex")
        before = self.path.read_bytes()
        self.assertEqual(json.loads(before)["tools"]["look"]["calls"], 1)
        with self.path.with_suffix(".lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            started = time.monotonic()
            self.proxy.record_call("act", False, started, 0, "codex")
            self.assertLess(time.monotonic() - started, 1)
            self.assertEqual(self.path.read_bytes(), before)
        self.proxy.record_call("look", False, time.monotonic(), 0, "codex")
        self.assertEqual(self.proxy.today_stats()["tools"]["look"]["calls"], 2)

    def test_malformed_counters_do_not_disable_recording_or_discard_valid_rows(self):
        self.proxy.record_call("look", False, time.monotonic(), 0, "codex")
        data = self.proxy.today_stats()
        data["clients"] = None
        data["tools"]["act"] = {"calls": "broken"}
        self.path.write_text(json.dumps(data))
        self.proxy.record_call("act", False, time.monotonic(), 0, "codex")
        recovered = json.loads(self.path.read_bytes())
        self.assertEqual(recovered["tools"]["look"]["calls"], 1)
        self.assertEqual(recovered["tools"]["act"]["calls"], 1)
        self.assertEqual(recovered["clients"]["codex"]["act"]["calls"], 1)
