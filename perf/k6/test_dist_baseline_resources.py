"""Regression coverage for resource attribution in the local distribution baseline."""

import importlib.util
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest


spec = importlib.util.spec_from_file_location(
    "dist_baseline", Path(__file__).resolve().parents[2] / "scripts/gates/dist-baseline.py"
)
baseline = importlib.util.module_from_spec(spec)
spec.loader.exec_module(baseline)


class ResourceSamples(unittest.TestCase):
    """Verify memory observations distinguish anonymous memory from tmpfs."""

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
