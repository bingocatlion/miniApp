"""Regression coverage for resource attribution in the local distribution baseline."""

import importlib.util
import json
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch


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

    def test_run_phase_rejects_a_normal_k6_exit_when_an_api_has_exited(self):
        """A successful load summary cannot certify a window with fewer API instances."""
        with TemporaryDirectory() as directory:
            output = Path(directory)
            summary = output / "cold-k6.json"
            payload = {"durationMs": 60_000,
                       "manifest": {"requests": 18_001, "failed": 0}, "launch": None}
            summary.write_text(json.dumps(payload), encoding="utf-8")
            args = SimpleNamespace(output=output, k6="fixture-k6", diagnostics=False, scale=1,
                                   manifest_vu_buffer_ms=500)
            services = SimpleNamespace(redis_cli=(), sample_postgres_cpu=lambda: 0)
            api = Mock(pid=42)
            api.poll.return_value = -9
            with patch.object(baseline, "snapshot_loads", return_value=0), \
                 patch.object(baseline, "redis_info", return_value="0"), \
                 patch.object(baseline, "cpu_seconds", return_value=[0]), \
                 patch.object(baseline.subprocess, "Popen") as process:
                process.return_value.wait.return_value = 0
                process.return_value.poll.return_value = 0
                with self.assertRaisesRegex(RuntimeError, "cold API process 42 exited -9"):
                    baseline.run_phase(args, output, "fixture-db", services, ((), (api,)),
                                       "fixture:", ({}, [], [], []), "cold", 60)
            self.assertEqual(json.loads(summary.read_text(encoding="utf-8")), payload)

    def test_run_phase_flushes_diagnostics_and_stops_k6_when_an_api_exits(self):
        """End an invalid window early while keeping the latest resource sample."""
        with TemporaryDirectory() as directory:
            output = Path(directory)
            args = SimpleNamespace(output=output, k6="fixture-k6", diagnostics=True, scale=1,
                                   manifest_vu_buffer_ms=500, inside_container=True)
            services = SimpleNamespace(redis_cli=(), sample_postgres_cpu=lambda: 0)
            api = Mock(pid=42)
            api.poll.return_value = -9
            resource = {"processResources": {"api": [None]}}
            with patch.object(baseline, "snapshot_loads", return_value=0), \
                 patch.object(baseline, "redis_info", return_value="0"), \
                 patch.object(baseline, "cpu_seconds", return_value=[0]), \
                 patch.object(baseline, "resource_sample", return_value=resource), \
                 patch.object(baseline.subprocess, "Popen") as process:
                load = process.return_value
                load.wait.side_effect = [subprocess.TimeoutExpired("fixture-k6", 10), -15]
                load.poll.return_value = None
                with self.assertRaisesRegex(RuntimeError, "cold API process 42 exited -9"):
                    baseline.run_phase(args, output, "fixture-db", services, ((), (api,)),
                                       "fixture:", ({}, [], [], []), "cold", 60)
                load.terminate.assert_called_once_with()
            self.assertEqual(json.loads((output / "cold-resources.jsonl").read_text()), resource)

    def test_run_phase_rejects_a_suspended_k6_window_and_retains_its_raw_summary(self):
        """A successful k6 exit cannot certify a window stretched by host sleep."""
        with TemporaryDirectory() as directory:
            output = Path(directory)
            summary = output / "cold-k6.json"
            payload = {
                "durationMs": 1_664_771.001877,
                "manifest": {"requests": 18_001, "failed": 0},
                "launch": None,
            }
            summary.write_text(json.dumps(payload), encoding="utf-8")
            args = SimpleNamespace(output=output, k6="fixture-k6", diagnostics=False, scale=1,
                                   manifest_vu_buffer_ms=500)
            services = SimpleNamespace(redis_cli=(), sample_postgres_cpu=lambda: 0)
            with patch.object(baseline, "snapshot_loads", return_value=0), \
                 patch.object(baseline, "redis_info", return_value="0"), \
                 patch.object(baseline.subprocess, "Popen") as process:
                process.return_value.wait.return_value = 0
                process.return_value.poll.return_value = 0
                with self.assertRaisesRegex(RuntimeError, "cold k6 elapsed .* exceeds"):
                    baseline.run_phase(args, output, "fixture-db", services, ((), ()),
                                       "fixture:", ({}, [], [], []), "cold", 60)
                self.assertEqual(json.loads(summary.read_text(encoding="utf-8")), payload)

                # The configured grace period may elapse while finishing requests.
                payload["durationMs"] = 70_000
                summary.write_text(json.dumps(payload), encoding="utf-8")
                result = baseline.run_phase(args, output, "fixture-db", services, ((), ()),
                                            "fixture:", ({}, [], [], []), "cold", 60)
                self.assertEqual(result["configuredDurationSeconds"], 60)
                self.assertEqual(result["durationMs"], 70_000)

    def test_postgres_sample_includes_active_waits_wal_and_checkpoints(self):
        """Correlate cumulative WAL and checkpoint I/O with the same wait snapshot."""
        waits = {"LWLock:WALWrite": 4}
        wal = {
            "records": 100, "bytes": 8192, "buffersFull": 2, "writes": 20, "syncs": 16,
            "writeMs": 8.1, "syncMs": 12.4, "timingEnabled": True,
            "resetAt": "2026-12-04T12:00:00+00:00",
        }
        checkpoints = {
            "timed": 2, "requested": 1, "writeMs": 68.7, "syncMs": 12.6,
            "buffersWritten": 320, "resetAt": "2026-12-04T12:00:00+00:00",
        }
        observed = {"waits": waits, "wal": wal, "checkpoints": checkpoints}
        with patch.object(baseline, "sql", return_value=json.dumps(observed)) as query:
            sample = baseline.resource_sample("fixture", 0, 30, False, None, ())
        self.assertEqual(sample.get("postgresActiveWaits"), waits)
        self.assertEqual(sample.get("postgresWal"), wal)
        self.assertEqual(sample.get("postgresCheckpoints"), checkpoints)
        self.assertIn("pg_stat_wal", query.call_args.args[1])
        self.assertIn("pg_stat_checkpointer", query.call_args.args[1])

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
