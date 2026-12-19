#!/usr/bin/env python3
"""Check that the k6 window diagnostics count loopback connection refusals."""

import base64
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile


def probe(work, endpoint, diagnostics):
    """Run all three workloads against a reserved port with no listener."""
    fixtures = {
        'config': {
            'origins': [endpoint] * 3, 'offsets': [0, 21], 'appsPerTenant': 2,
            'launch': {
                'signingKey': base64.urlsafe_b64encode(bytes(32)).decode().rstrip('='),
                'hostKey': 'synthetic',
            },
        },
        'apps': ['hot-app', 'cold-app'],
        'tokens': ['synthetic'] * 21,
        'launch-devices': ['synthetic'],
    }
    for name, value in fixtures.items():
        (work / f'{name}.json').write_text(json.dumps(value))
    summary = work / 'summary.json'
    env = os.environ | {
        'DIST_FIXTURE': str(work), 'DIST_SUMMARY': str(summary), 'DIST_PHASE': 'warm',
        'DIST_DURATION': '2s', 'DIST_SCALE': '0.01',
        'DIST_DIAGNOSTICS': '1' if diagnostics else '0',
    }
    subprocess.run(['k6', 'run', '--quiet', '--no-usage-report', '--log-output', 'none',
                    str(Path(__file__).with_name('dist.js').resolve())], env=env, check=True)
    return json.loads(summary.read_text())


def manifest_vu_profile(work, buffer_ms):
    """Inspect the arrival rates and VU limits without starting a workload."""
    env = os.environ | {
        'DIST_FIXTURE': str(work), 'DIST_PHASE': 'warm', 'DIST_DURATION': '2s',
        'DIST_SCALE': '1', 'DIST_MANIFEST_VU_BUFFER_MS': str(buffer_ms),
    }
    workload = Path(__file__).with_name('dist.js').resolve()
    result = subprocess.check_output(['k6', 'inspect', '--include-system-env-vars', str(workload)],
                                     env=env, text=True)
    return {name: (scenario['rate'], scenario['preAllocatedVUs'], scenario['maxVUs'])
            for name, scenario in json.loads(result)['scenarios'].items()}


def main():
    """Verify that the aggregate and optional per-window counters agree."""
    with socket.socket() as candidate:
        candidate.bind(('127.0.0.1', 0))
        endpoint = f'http://127.0.0.1:{candidate.getsockname()[1]}'
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)

        standard = probe(work, endpoint, diagnostics=False)
        assert 'requestWindows' not in standard
        assert standard['manifest']['transportErrors'] == standard['manifest']['requests'] > 0
        assert standard['launch']['transportErrors'] == standard['launch']['requests'] > 0

        data = probe(work, endpoint, diagnostics=True)
        window, = data['requestWindows']
        assert (window['startSeconds'], window['endSeconds']) == (0, 2)
        scenarios = window['scenarios']
        assert set(scenarios) == {'hot', 'cold', 'launch'}
        for sample in scenarios.values():
            assert sample['requests'] > 0
            assert sample['transportErrorCounts'] == {'1212': sample['requests']}, sample
        assert scenarios['hot']['requests'] + scenarios['cold']['requests'] == data['manifest']['requests']
        assert scenarios['launch']['requests'] == data['launch']['requests']
        assert manifest_vu_profile(work, 500) == {
            'hot': (900, 450, 2700), 'cold': (100, 50, 300), 'launch': (500, 250, 1500),
        }
        assert manifest_vu_profile(work, 800) == {
            'hot': (900, 720, 2700), 'cold': (100, 80, 300), 'launch': (500, 250, 1500),
        }
        print(json.dumps(window, indent=2))


if __name__ == '__main__':
    main()
