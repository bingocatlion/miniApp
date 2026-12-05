"""Regression coverage for resource attribution in the local distribution baseline."""

import importlib.util
import json
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location(
    "dist_baseline", Path(__file__).resolve().parents[2] / "scripts/gates/dist-baseline.py"
)
baseline = importlib.util.module_from_spec(spec)
spec.loader.exec_module(baseline)


class BenchmarkPhases(unittest.TestCase):
    """Keep every timed phase visible without shortening the recorded benchmark."""

    def test_warmup_is_optional_and_adds_its_own_phase(self):
        """Record startup load separately while preserving the full cold and warm windows."""
        self.assertEqual(baseline.benchmark_phases(60, 0, 1800), [("cold", 60), ("warm", 1800)])
        self.assertEqual(
            baseline.benchmark_phases(60, 120, 1800),
            [("cold", 60), ("warmup", 120), ("warm", 1800)],
        )

    def test_cold_only_does_not_schedule_a_warm_workload(self):
        """Allow an independent PF-02 retry with the original cold duration."""
        self.assertEqual(baseline.benchmark_phases(60, 0, 1800, phase="cold"), [("cold", 60)])

    def test_warm_only_keeps_the_optional_warmup_and_full_measurement(self):
        """The mixed-load retry does not need to run PF-02 first."""
        self.assertEqual(
            baseline.benchmark_phases(60, 120, 1800, phase="warm"),
            [("warmup", 120), ("warm", 1800)],
        )


    def test_wal_sync_override_requires_the_isolated_database(self):
        """Reject overrides before connecting to an externally managed PostgreSQL."""
        result = subprocess.run(
            [sys.executable, baseline.__file__, "--server", "unused", "--migrate", "unused",
             "--k6", "unused", "--output", "unused", "--wal-sync-method", "fsync"],
            capture_output=True, text=True,
        )
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("--wal-sync-method requires --inside-container", result.stderr)


class ResourceSamples(unittest.TestCase):
    """Verify memory observations distinguish anonymous memory from tmpfs."""

    def test_postgres_sample_includes_active_waits_and_wal_counters(self):
        """Keep cumulative WAL I/O data alongside each bounded wait snapshot."""
        waits = {"LWLock:WALWrite": 4}
        wal = {
            "records": 100, "bytes": 8192, "buffersFull": 2, "writes": 20, "syncs": 16,
            "writeMs": 8.1, "syncMs": 12.4, "timingEnabled": True,
            "resetAt": "2026-12-04T12:00:00+00:00",
        }
        with patch.object(baseline, "sql", return_value=json.dumps({"waits": waits, "wal": wal})) as query:
            sample = baseline.resource_sample("fixture", 0, 30, False, None, ())
        self.assertEqual(sample.get("postgresActiveWaits"), waits)
        self.assertEqual(sample.get("postgresWal"), wal)
        self.assertIn("pg_stat_wal", query.call_args.args[1])

    def test_cgroup_memory_retains_reclaimable_and_shared_file_components(self):
        """Keep the kernel counters separate so shared memory is never double-counted."""
        with TemporaryDirectory() as directory:
            group = Path(directory)
            (group / "cpu.stat").write_text("usage_usec 100\nthrottled_usec 3\n")
            (group / "memory.current").write_text("2048\n")
            (group / "memory.events").write_text("oom 1\noom_kill 1\n")
            (group / "memory.stat").write_text("anon 512\nfile 1024\nshmem 768\nkernel 128\npgfault 7\n")
            sample = baseline.cgroup_sample(group)
            self.assertEqual(sample["memoryCurrentBytes"], 2048)
            self.assertEqual(sample["memoryEvents"], {"oom": 1, "oom_kill": 1})
            self.assertEqual(sample.get("memoryStatBytes"), {"anon": 512, "file": 1024, "shmem": 768, "kernel": 128})

    def test_process_sample_attributes_resident_memory_to_a_live_process(self):
        """Keep only numeric memory and thread measurements for the tracked PID."""
        with TemporaryDirectory() as directory:
            processes = Path(directory)
            status = processes / "42" / "status"
            status.parent.mkdir()
            status.write_text("Name:\tk6\nRssAnon:\t1024 kB\nRssFile:\t512 kB\nRssShmem:\t128 kB\nThreads:\t6\n")
            self.assertEqual(
                baseline.process_sample(42, processes),
                {"anonymousRssBytes": 1048576, "fileRssBytes": 524288, "sharedRssBytes": 131072, "threads": 6},
            )
            self.assertIsNone(baseline.process_sample(43, processes))
