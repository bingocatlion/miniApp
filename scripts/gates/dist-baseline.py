#!/usr/bin/env python3
"""Measure the F3 distribution hot paths through three isolated local API processes."""

import argparse
import base64
import contextlib
import csv
import hashlib
import hmac
import io
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import time
import urllib.parse
import urllib.request
import uuid
from typing import Callable, NamedTuple

ROOT = Path(__file__).resolve().parents[2]
PERF = ROOT / 'perf/k6'
SERVER = ROOT / 'crates/mp-server'
SAMPLE = ROOT / 'dimina/shared/jsapp/wx92269e3b2f304afc/wx92269e3b2f304afc.zip'
ALPHABET = '0123456789ABCDEFGHJKMNPQRSTVWXYZ'
COUNTS = {'tenants': 200, 'apps': 20000, 'devices': 100000, 'launchDevices': 5000}


class TestServices(NamedTuple):
    """Local database endpoints and measurement entry points."""

    database_url: str
    redis_url: str
    redis_cli: list[str]
    sample_postgres_cpu: Callable[[], float]


def run(args, **kwargs):
    """Treat failures from provisioning and measurement tools as gate failures."""
    return subprocess.run(args, check=True, text=True, **kwargs)


def sql(database, content, **run_options):
    """Run fixture SQL in one session without relying on the operator's psql config."""
    return run(['psql', '-XqAt', '-v', 'ON_ERROR_STOP=1', '-d', database], input=content,
               capture_output=True, **run_options).stdout.strip()


def public_ref(prefix, identifier):
    """Encode the same Crockford digits as the platform's public UUID references."""
    return prefix + ''.join(ALPHABET[(identifier.int >> shift) & 31] for shift in range(125, -1, -5))


def b64(data):
    """Encode a synthetic credential in unpadded base64url form."""
    return base64.urlsafe_b64encode(data).decode().rstrip('=')


def write_json(path, data):
    """Write an aggregate report or an input inside the private fixture directory."""
    temporary = path.with_suffix('.tmp')
    temporary.write_text(json.dumps(data, indent=2) + '\n')
    temporary.replace(path)


def docker_services():
    """Verify the benchmark can only affect the throwaway loopback Docker fixture."""
    parent = urllib.parse.urlsplit(os.environ['DATABASE_URL'])
    redis = urllib.parse.urlsplit(os.environ['MP_TEST_REDIS_URL'])
    if parent.hostname != '127.0.0.1' or redis.hostname != '127.0.0.1':
        raise ValueError('The load fixture requires loopback PostgreSQL and Redis')
    pg = os.environ['MP_TEST_ENV_PG_CONTAINER']
    redis_container = os.environ['MP_TEST_ENV_REDIS_CONTAINER']
    for container in (pg, redis_container):
        label = run(['docker', 'inspect', '-f', '{{index .Config.Labels "mp.test-env"}}',
                     container], capture_output=True).stdout.strip()
        if label != '1' or not container.startswith(os.environ['MP_TEST_ENV_ID'] + '-'):
            raise ValueError('The load fixture requires disposable test-env containers')
    def sample_postgres_cpu():
        """Get aggregate CPU for the separate PostgreSQL container."""
        percent = run(['docker', 'stats', '--no-stream', '--format', '{{.CPUPerc}}', pg],
                      capture_output=True).stdout.strip()
        return float(percent.removesuffix('%'))

    return TestServices(parent.geturl(), redis.geturl(),
                        ['docker', 'exec', '-i', redis_container, 'redis-cli'], sample_postgres_cpu)


def postgres_cpu_sampler(pid):
    """Measure postmaster and backend CPU inside the isolated Linux container."""
    ticks_per_second = os.sysconf('SC_CLK_TCK')

    def snapshot():
        """Count current workers and CPU of workers already reaped by the postmaster."""
        proc = Path('/proc') / str(pid)
        workers = (proc / 'task' / str(pid) / 'children').read_text().split()
        fields = (proc / 'stat').read_text().rsplit(')', 1)[1].split()
        ticks = sum(map(int, fields[11:15]))
        for worker in workers:
            try:
                fields = (Path('/proc') / worker / 'stat').read_text().rsplit(')', 1)[1].split()
            except FileNotFoundError:
                continue
            ticks += sum(map(int, fields[11:13]))
        return time.monotonic(), ticks

    previous_time, previous_ticks = snapshot()

    def sample():
        """Return interval CPU as a percentage of one logical core."""
        nonlocal previous_time, previous_ticks
        now, ticks = snapshot()
        percent = 100 * (ticks - previous_ticks) / ((now - previous_time) * ticks_per_second)
        previous_time, previous_ticks = now, ticks
        return round(max(0, percent), 2)

    return sample


@contextlib.contextmanager
def isolated_services(private, diagnostics, wal_sync_method):
    """Start both services next to k6 and the API inside one dedicated container."""
    if not Path('/.dockerenv').is_file():
        raise ValueError('The shared loopback fixture must run inside Docker')
    if any(name != 'lo' and int((Path('/sys/class/net') / name / 'flags').read_text(), 16) & 1
           for _, name in socket.if_nameindex()):
        raise ValueError('The shared loopback fixture requires docker run --network none')
    pg_data = private / 'postgres'
    run(['initdb', '-D', pg_data, '-U', 'postgres', '-A', 'trust', '--no-locale', '--encoding=UTF8'],
        stdout=subprocess.DEVNULL)
    postgres = ['postgres', '-D', pg_data, '-h', '127.0.0.1', '-k', '',
                '-c', 'shared_preload_libraries=pg_stat_statements']
    if diagnostics:
        postgres += ['-c', 'track_wal_io_timing=on']
    if wal_sync_method:
        postgres += ['-c', f'wal_sync_method={wal_sync_method}']
    with contextlib.ExitStack() as cleanup:
        for name, command in (
            ('postgres', postgres),
            ('redis', ['redis-server', '--bind', '127.0.0.1', '--save', '', '--appendonly', 'no',
                       '--dir', private]),
        ):
            log = cleanup.enter_context((private / f'{name}.log').open('w'))
            process = subprocess.Popen(command, stdout=log, stderr=log)
            cleanup.callback(stop, process)
            probe = (['pg_isready', '-h', '127.0.0.1', '-U', 'postgres']
                     if name == 'postgres' else ['redis-cli', 'ping'])
            deadline = time.monotonic() + 15
            while subprocess.run(probe, capture_output=True).returncode:
                if process.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError(f'{name} startup failed; see {name}.log')
                time.sleep(0.15)
            if name == 'postgres':
                pg_cpu = postgres_cpu_sampler(process.pid)
        yield TestServices('postgres://postgres@127.0.0.1:5432/postgres?sslmode=disable',
                           'redis://127.0.0.1:6379', ['redis-cli'], pg_cpu)


@contextlib.contextmanager
def test_services(private, inside_container, diagnostics, wal_sync_method):
    """Choose the dedicated Linux fixture or the published-port Desktop fixture."""
    if inside_container:
        with isolated_services(private, diagnostics, wal_sync_method) as services:
            yield services
    else:
        yield docker_services()


def storage_env(args, private, database_url, redis_url):
    """Prepare the official seed, database owner and restricted serving login."""
    parent = urllib.parse.urlsplit(database_url)
    admin = parent._replace(path='/postgres').geturl()
    password = secrets.token_urlsafe(27)
    database = f'{parent.hostname}:{parent.port}/mp_platform?sslmode=disable'
    migration = os.environ | {
        'RUN_MODE': 'development',
        'MP_MIGRATE_ADMIN_URL': admin,
        'MP_MIGRATE_URL': f'postgres://mp_migrate_local:{password}@{database}',
        'MP_MIGRATE_PASSWORD': password,
    }
    for command in (['bootstrap-local'], ['up', '--set', 'core'], ['grant-local-service']):
        run([args.migrate, *command], env=migration)
    service_url = f'postgres://mp_service_local:{password}@{database}'
    run([args.migrate, 'check', '--url', service_url], env=migration)
    owner = parent._replace(path='/mp_platform').geturl()
    sql(owner, 'CREATE EXTENSION IF NOT EXISTS pg_stat_statements;')
    key = private / 'kms.bin'
    key.write_bytes(secrets.token_bytes(32))
    env = os.environ | {
        'RUN_MODE': 'development', 'MP_ROLE': 'api', 'DATABASE_URL': service_url,
        'KMS_BACKEND': 'local', 'KMS_LOCAL_KEY_FILE': str(key),
        'KMS_TENANT_KEY_WRAP_REF': 'perf-tenant', 'KMS_HOST_KEY_WRAP_REF': 'perf-host',
        'STORAGE_BACKEND': 'local', 'FS_LOCAL_BASE_PATH': str(private / 'objects'),
        'PACKAGE_BUCKET': 'private', 'APP__STORAGE_TRANSFER__BASE_URL': 'http://127.0.0.1:18080',
        'APP__STORAGE_TRANSFER__SIGNING_KEY': secrets.token_hex(32),
        'CACHE_BACKEND': 'redis', 'REDIS_MODE': 'standalone', 'REDIS_URL': redis_url,
        'CASBIN_MODEL_PATH': str(SERVER / 'casbin/model.conf'), 'LOG_FILE_ENABLED': 'false',
        'LOG_CONSOLE_ENABLED': 'true',
        'HTTP_RATE_LIMIT_MAX_REQUESTS': '120000',
        'HTTP_RATE_LIMIT_BACKEND': 'redis', 'DIST_MANIFEST_RPM_PER_IP': '120000',
        'DIST_BENCHMARK_SHARED_SNAPSHOTS': '1',
    }
    return owner, env


def seed_sample(args, private, env):
    """Issue one real host key and publish the repository's Dimina example."""
    result = run([args.server, '--log-level', 'warn', 'seed', 'sample-app', '--package', SAMPLE],
                 cwd=private, env=env, capture_output=True)
    return json.loads(result.stdout.splitlines()[-1])


def seed_fixture(private, database, receipt):
    """Keep the real publication and fill the remaining distribution data in bulk."""
    columns = sql(database, """
        SELECT t.id, h.id, o.id, o.owner_user_id, a.id
        FROM public.tenants t
        JOIN mp_identity.host_app h ON h.tenant_id = t.id
        JOIN mp_developer.developer_org o ON o.tenant_id = t.id
        JOIN mp_miniapp.miniapp a ON a.tenant_id = t.id
        WHERE t.domain = 'sample-app.demo.invalid';
    """).split('|')
    source_tenant, source_host, source_org, source_owner, source_app = columns
    tenant_rows, app_rows, device_rows = [], [], []
    apps, tokens, launch_devices, cold_keys = [], [], [], []
    offsets = [0]
    apps_per_tenant = COUNTS['apps'] // COUNTS['tenants']
    per_tenant, extra = divmod(COUNTS['devices'] - COUNTS['launchDevices'], COUNTS['tenants'] - 1)
    for index in range(COUNTS['tenants']):
        if index == 0:
            tenant, host, org, owner = source_tenant, source_host, source_org, source_owner
        else:
            tenant, host, org = (uuid.uuid4() for _ in range(3))
            owner = 800000 + index
            tenant_rows.append((tenant, host, org, owner, f'p{index}.example.test',
                                public_ref('mp_tnt_', tenant), public_ref('mp_host_', host),
                                public_ref('mp_org_', org), True))
        for app_index in range(apps_per_tenant):
            if index == 0 and app_index == 0:
                apps.append(receipt['release']['app_id'])
                app_rows.append((tenant, host, org, owner, source_app, apps[-1], None, None, False))
                continue
            app = uuid.uuid4()
            apps.append(public_ref('mp_app_', app))
            app_rows.append((tenant, host, org, owner, app, apps[-1], uuid.uuid4(), uuid.uuid4(), True))
            if app_index > 0:
                # CacheKeyspace replaces the logical mp: prefix with the run namespace.
                cold_keys.append(f'{tenant}:manifest:{app}')
        device_count = COUNTS['launchDevices'] if index == 0 else per_tenant + int(index <= extra)
        for _ in range(device_count):
            device = uuid.uuid4()
            token = 'mpmt_' + b64(secrets.token_bytes(32))
            tokens.append(token)
            device_rows.append((tenant, host, device, secrets.token_hex(32),
                                hashlib.sha256(token.encode()).hexdigest()))
            if index == 0:
                launch_devices.append(public_ref('mp_dk_', device))
        offsets.append(len(tokens))

    # Use one session for transaction-local staging and keep synthetic raw tokens off psql stdout.
    bulk = io.StringIO()
    bulk.write('BEGIN;\n' + (PERF / 'dist-fixture.sql').read_text())
    for table, rows in (('perf_tenant', tenant_rows), ('perf_app', app_rows), ('perf_device', device_rows)):
        bulk.write(f'COPY {table} FROM STDIN WITH (FORMAT csv);\n')
        csv.writer(bulk, lineterminator='\n').writerows(rows)
        bulk.write('\\.\n')
    bulk.write((PERF / 'dist-fixture-install.sql').read_text() + '\nCOMMIT;\nANALYZE;\n')
    sql(database, bulk.getvalue())
    observed = sql(database, """
        SELECT json_build_object(
          'tenants', (SELECT count(*) FROM public.tenants WHERE domain LIKE 'p%.example.test' OR domain = 'sample-app.demo.invalid'),
          'apps', (SELECT count(*) FROM mp_miniapp.miniapp WHERE state = 'active' AND listing = 'listed'),
          'devices', (SELECT count(*) FROM mp_auth.device_key),
          'tokens', (SELECT count(*) FROM mp_dist.manifest_token));
    """)
    expected = {key: COUNTS[key] for key in ('tenants', 'apps', 'devices')} | {'tokens': COUNTS['devices']}
    if json.loads(observed) != expected:
        raise RuntimeError(f'Unexpected fixture cardinality {observed}')

    for name, values in (('apps', apps), ('tokens', tokens), ('launch-devices', launch_devices)):
        (private / f'{name}.json').write_text(json.dumps(values, separators=(',', ':')))
    extract = hmac.digest(receipt['host_key'].encode(), receipt['host_key_secret'].encode(), 'sha256')
    signing = hmac.digest(extract, b'mp-host-sign-v1\x01', 'sha256')
    print(f'Seeded {expected}', flush=True)
    return ({'offsets': offsets, 'appsPerTenant': apps_per_tenant,
             'launch': {'hostKey': receipt['host_key'], 'signingKey': b64(signing)}},
            apps, tokens, cold_keys)


@contextlib.contextmanager
def start_servers(args, private, env, prefix):
    """Bind three API processes to ephemeral loopback ports and always reap them."""
    with contextlib.ExitStack() as cleanup:
        sockets = [cleanup.enter_context(socket.socket()) for _ in range(3)]
        for sock in sockets:
            sock.bind(('127.0.0.1', 0))
        ports = [sock.getsockname()[1] for sock in sockets]
        processes, origins = [], []
        for sock, port in zip(sockets, ports):
            sock.close()
            logpath = private / f'{prefix}-{port}.log'
            logfile = cleanup.enter_context(logpath.open('w'))
            proc = subprocess.Popen([args.server, '--log-level', 'warn', 'serve', '--host',
                                     '127.0.0.1', '--port', str(port)],
                                    cwd=private, env=env | {'REDIS_KEY_PREFIX': prefix},
                                    stdout=logfile, stderr=logfile)
            cleanup.callback(stop, proc)
            processes.append(proc)
            origin = f'http://127.0.0.1:{port}'
            origins.append(origin)
            deadline = time.monotonic() + 90
            while True:
                if proc.poll() is not None or time.monotonic() > deadline:
                    (args.output / f'api-{port}-startup.log').write_bytes(logpath.read_bytes())
                    raise RuntimeError(f'API startup failed for {origin}, status={proc.returncode}')
                try:
                    with urllib.request.urlopen(origin + '/api/v1/health/live', timeout=1) as ready:
                        if ready.status == 200:
                            break
                except OSError:
                    pass
                time.sleep(0.15)
        yield origins, processes


def stop(proc):
    """Stop a child without leaving a test server or a k6 process behind."""
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=8)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def warm_up(origins, layout, apps, tokens, origin_offset=0):
    """Populate the process and Redis caches for the known hot releases."""
    from concurrent.futures import ThreadPoolExecutor
    def fetch(tenant):
        app = apps[tenant * layout['appsPerTenant']]
        token = tokens[layout['offsets'][tenant]]
        origin = origins[(tenant + origin_offset) % len(origins)]
        with urllib.request.urlopen(f'{origin}/v1/dist/apps/{app}/manifest?mt={token}', timeout=5) as reply:
            if not json.load(reply)['data'].get('packageUrl'):
                raise RuntimeError('Warmup did not produce a signed package URL')
    with ThreadPoolExecutor(max_workers=12) as threads:
        list(threads.map(fetch, range(COUNTS['tenants'])))


def snapshot_loads(database):
    """Count the actual PostgreSQL release-snapshot SELECTs in the disposable cluster."""
    return int(sql(database, """
      SELECT COALESCE(sum(calls),0) FROM pg_stat_statements
      WHERE query LIKE '%FROM mp_miniapp.miniapp AS app%'
          AND query LIKE '%AS releases ON %';
    """))


def redis_info(redis_cli, section, key):
    """Read one field from the disposable Redis instance's INFO response."""
    info = run([*redis_cli, 'INFO', section], capture_output=True).stdout
    return next(line.split(':', 1)[1] for line in info.splitlines() if line.startswith(key + ':'))


def evict_cold(redis_cli, prefix, keys):
    """Expire only synthetic cold release snapshots, preserving hot releases and tokens."""
    def resp(command):
        return f'*{len(command)}\r\n' + ''.join(f'${len(word)}\r\n{word}\r\n' for word in command)
    chunks = [resp(['UNLINK', *(prefix + key for key in keys[index:index + 500])])
              for index in range(0, len(keys), 500)]
    reply = run([*redis_cli, '--pipe'],
                input=''.join(chunks), capture_output=True).stdout
    if 'errors: 0' not in reply:
        raise RuntimeError('Failed to evict synthetic Redis snapshot keys')


def cpu_seconds(processes):
    """Read each local process's accumulated CPU time in seconds."""
    totals = []
    for process in processes:
        duration = run(['ps', '-p', str(process.pid), '-o', 'time='], capture_output=True).stdout.strip()
        totals.append(parse_cpu_seconds(duration))
    return totals


def parse_cpu_seconds(duration):
    """Convert ps CPU time to seconds across short and long process lifetimes."""
    return sum(float(part) * 60 ** place for place, part in enumerate(reversed(duration.split(':'))))


def cgroup_sample(root=Path('/sys/fs/cgroup')):
    """Read cgroup v2 CPU, memory composition and pressure counters when available."""
    if not (root / 'cpu.stat').is_file():
        return None
    cpu = dict(line.split() for line in (root / 'cpu.stat').read_text().splitlines())
    memory = dict(line.split() for line in (root / 'memory.events').read_text().splitlines())
    memory_fields = {'anon', 'file', 'shmem', 'kernel', 'sock', 'inactive_file'}
    # Linux counts tmpfs and shared memory in both 'file' and its 'shmem' breakdown.
    memory_stat = {key: int(value) for key, value in (
        line.split() for line in (root / 'memory.stat').read_text().splitlines()
    ) if key in memory_fields}
    pressure = {}
    for resource in ('cpu', 'memory', 'io'):
        path = root / f'{resource}.pressure'
        if path.is_file():
            pressure[resource] = {parts[0]: int(parts[-1].removeprefix('total='))
                                  for parts in map(str.split, path.read_text().splitlines())}
    return {
        'cpuUsageUsec': int(cpu['usage_usec']),
        'cpuThrottledUsec': int(cpu.get('throttled_usec', 0)),
        'memoryCurrentBytes': int((root / 'memory.current').read_text()),
        'memoryStatBytes': memory_stat,
        'memoryEvents': {name: int(count) for name, count in memory.items()},
        'pressureTotalUsec': pressure,
    }


def process_sample(pid, root=Path('/proc')):
    """Read resident memory and thread counts for one benchmark process."""
    try:
        status = (root / str(pid) / 'status').read_text()
    except FileNotFoundError:
        return None
    counters = {
        'RssAnon': ('anonymousRssBytes', 1024),
        'RssFile': ('fileRssBytes', 1024),
        'RssShmem': ('sharedRssBytes', 1024),
        'Threads': ('threads', 1),
    }
    result = {}
    for line in status.splitlines():
        key, _, value = line.partition(':')
        if key in counters:
            field, scale = counters[key]
            result[field] = int(value.split()[0]) * scale
    return result


def resource_sample(database, started, postgres_cpu, inside_container, load, api):
    """Timestamp database waits, WAL and checkpoint I/O, pressure and process memory."""
    sample = {
        'elapsedSeconds': round(time.monotonic() - started, 3),
        'postgresCpuPctOfOneCore': postgres_cpu,
        'containerCgroup': cgroup_sample() if inside_container else None,
    }
    if inside_container:
        sample['processResources'] = {
            'k6': process_sample(load.pid),
            'api': [process_sample(process.pid) for process in api],
        }
    try:
        observed = json.loads(sql(database, """
          WITH active_waits AS (
            SELECT COALESCE(wait_event_type || ':' || wait_event, 'running') AS wait_kind,
                   count(*) AS backends
            FROM pg_stat_activity
            WHERE datname = current_database() AND state = 'active' AND pid <> pg_backend_pid()
            GROUP BY 1
          ), wal AS (
            SELECT to_jsonb(stats) AS counters FROM pg_stat_wal AS stats
          )
          SELECT json_build_object(
              'waits', (SELECT COALESCE(json_object_agg(wait_kind, backends), '{}'::json)
                        FROM active_waits),
              'checkpoints', (SELECT json_build_object(
                  'timed', num_timed, 'requested', num_requested,
                  'writeMs', write_time, 'syncMs', sync_time,
                  'buffersWritten', buffers_written, 'resetAt', stats_reset
              ) FROM pg_stat_checkpointer),
              'wal', json_build_object(
                  'records', counters -> 'wal_records', 'bytes', counters -> 'wal_bytes',
                  'buffersFull', counters -> 'wal_buffers_full', 'writes', counters -> 'wal_write',
                  'syncs', counters -> 'wal_sync', 'writeMs', counters -> 'wal_write_time',
                  'syncMs', counters -> 'wal_sync_time', 'resetAt', counters -> 'stats_reset',
                  'timingEnabled', current_setting('track_wal_io_timing')::boolean
              )
          ) FROM wal;
        """, timeout=3))
        sample['postgresActiveWaits'] = observed['waits']
        sample['postgresWal'] = observed['wal']
        sample['postgresCheckpoints'] = observed['checkpoints']
    except subprocess.TimeoutExpired:
        sample['postgresSampleError'] = 'timeout'
    except subprocess.CalledProcessError:
        sample['postgresSampleError'] = 'query_failed'
    return sample


def run_phase(args, private, database, services, servers, prefix, fixture, phase, duration):
    """Run one timed scenario and collect its database and process CPU deltas."""
    workload = 'cold' if phase == 'cold' else 'warm'
    layout, apps, tokens, cold_keys = fixture
    target = args.output / (phase + '-k6.json')
    origins, processes = servers
    redis_cli = services.redis_cli
    write_json(private / 'config.json', layout | {'origins': origins})
    if workload == 'warm':
        # Remove cold Redis entries and allow the 10s process TTL from PF-02 to expire.
        evict_cold(redis_cli, prefix, cold_keys)
        time.sleep(11)
        warm_up(origins, layout, apps, tokens)
        before_peer_warmup = snapshot_loads(database)
        warm_up(origins, layout, apps, tokens, origin_offset=1)
        peer_loads = snapshot_loads(database) - before_peer_warmup
        if peer_loads:
            raise RuntimeError(f'Peer API reloaded {peer_loads} warm release snapshots from PostgreSQL')
        print(f'Peer API reused {COUNTS["tenants"]} release snapshots without PostgreSQL reloads', flush=True)
    queries_before = snapshot_loads(database)
    redis_connections_before = int(redis_info(redis_cli, 'stats', 'total_connections_received'))
    services.sample_postgres_cpu()
    before = cpu_seconds(processes)
    started = time.monotonic()
    pg_cpu = []
    resources = []
    last_eviction = started
    with contextlib.ExitStack() as output:
        log = output.enter_context((args.output / (phase + '-k6.log')).open('w'))
        samples_log = (output.enter_context((args.output / (phase + '-resources.jsonl')).open('w', buffering=1))
                       if args.diagnostics else None)
        load = subprocess.Popen(
            [args.k6, 'run', '--quiet', '--no-color', '--no-usage-report', '--log-output', 'none',
             PERF / 'dist.js'],
            env=os.environ | {
                'DIST_FIXTURE': str(private), 'DIST_SUMMARY': str(target),
                'DIST_PHASE': workload, 'DIST_DURATION': f'{duration}s', 'DIST_SCALE': str(args.scale),
                'DIST_DIAGNOSTICS': '1' if args.diagnostics else '0',
                'DIST_MANIFEST_VU_BUFFER_MS': str(args.manifest_vu_buffer_ms),
            }, stdout=log, stderr=log)
        try:
            while True:
                try:
                    status = load.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    status = None
                exits = [f'API process {proc.pid} exited {code}' for proc in processes
                         if (code := proc.poll()) is not None]
                if status is None or exits:
                    pg_cpu.append(services.sample_postgres_cpu())
                    if samples_log is not None:
                        sample = resource_sample(database, started, pg_cpu[-1], args.inside_container,
                                                 load, processes)
                        samples_log.write(json.dumps(sample) + '\n')
                        resources.append(sample)
                if exits:
                    raise RuntimeError(f'{phase} {"; ".join(exits)}; see {log.name}')
                if status is not None:
                    if status:
                        raise RuntimeError(f'k6 {phase} exited {status}; see {log.name}')
                    break
                if workload == 'warm' and time.monotonic() - last_eviction >= 150:
                    evict_cold(redis_cli, prefix, cold_keys)
                    last_eviction = time.monotonic()
                    print(f'{phase} phase at {round(last_eviction - started)}s', flush=True)
        finally:
            stop(load)
    after = cpu_seconds(processes)
    elapsed = time.monotonic() - started
    summary = json.loads(target.read_text())
    # dist.js allows 10 seconds to finish in-flight requests. Allow another
    # second for driver overhead before treating the elapsed time as invalid.
    latest_finish_ms = (duration + 11) * 1000
    duration_ms = summary['durationMs']
    if duration_ms > latest_finish_ms:
        raise RuntimeError(
            f'{phase} k6 elapsed {duration_ms:.0f} ms exceeds {latest_finish_ms} ms; '
            f'raw summary retained at {target}'
        )
    loads = snapshot_loads(database) - queries_before
    redis_connections = int(redis_info(redis_cli, 'stats', 'total_connections_received')) - redis_connections_before
    manifest = summary['manifest']
    successful_manifests = manifest['requests'] - manifest['failed']
    for surface in ('manifest', 'launch'):
        if summary[surface]:
            summary[surface]['requestsPerSecond'] = round(
                summary[surface]['requests'] / duration, 2)
    return summary | {
        'configuredDurationSeconds': duration,
        'snapshotPostgresLoads': loads,
        'redisConnectionsAccepted': redis_connections,
        'manifestSnapshotHitRateLowerBound': (
            max(0, 1 - loads / successful_manifests) if successful_manifests else None
        ),
        'apiCpuPctOfOneCore': [round(100 * (end - start) / elapsed, 2)
                               for start, end in zip(before, after)],
        'postgresCpuPctOfOneCoreSamples': pg_cpu,
        **({'resourceSamples': resources} if args.diagnostics else {}),
    }


def main():
    """Run the selected cache phases and leave progressive aggregate results."""
    parser = argparse.ArgumentParser(description=__doc__)
    for tool in ('server', 'migrate', 'k6', 'output'):
        parser.add_argument(f'--{tool}', type=Path, required=True)
    parser.add_argument('--phase', choices=('all', 'cold', 'warm'), default='all',
                        help='measure both phases or retry one in a fresh fixture')
    parser.add_argument('--warm-seconds', type=int, default=1800)
    parser.add_argument('--warmup-seconds', type=int, default=0,
                        help='add a separately reported mixed-load warmup before the timed warm phase')
    parser.add_argument('--cold-seconds', type=int, default=60, choices=range(1, 67), metavar='1..66')
    parser.add_argument('--scale', type=float, default=1)
    parser.add_argument('--diagnostics', action='store_true',
                        help='include request windows and PostgreSQL and container resource samples')
    parser.add_argument('--manifest-vu-buffer-ms', type=int, default=500, choices=range(1, 3001),
                        metavar='1..3000', help='request-time budget used to preallocate manifest VUs')
    parser.add_argument('--inside-container', action='store_true',
                        help='start private PostgreSQL and Redis in the dedicated benchmark container')
    parser.add_argument('--wal-sync-method', choices=('fdatasync', 'fsync'),
                        help='override the durable WAL sync method only for the private PostgreSQL')
    args = parser.parse_args()
    if args.warm_seconds < 1 or args.warmup_seconds < 0 or not 0 < args.scale <= 1:
        parser.error('invalid workload duration or rate scale')
    if args.phase == 'cold' and args.warmup_seconds:
        parser.error('--warmup-seconds requires the warm phase')
    if args.wal_sync_method and not args.inside_container:
        parser.error('--wal-sync-method requires --inside-container')
    for tool in ('server', 'migrate', 'k6', 'output'):
        setattr(args, tool, getattr(args, tool).resolve())
    args.output.mkdir(parents=True, exist_ok=True)
    os.umask(0o077)
    os.chdir(ROOT)
    with tempfile.TemporaryDirectory(prefix='miniapp-dist-perf-') as directory:
        private = Path(directory)
        with test_services(private, args.inside_container, args.diagnostics, args.wal_sync_method) as services:
            run_benchmark(args, private, services)


def benchmark_phases(cold_seconds, warmup_seconds, warm_seconds, phase='all'):
    """Return the timed benchmark phases in execution order."""
    phases = [('cold', cold_seconds)] if phase in ('all', 'cold') else []
    if phase == 'cold':
        return phases
    if warmup_seconds:
        phases.append(('warmup', warmup_seconds))
    phases.append(('warm', warm_seconds))
    return phases


def run_benchmark(args, private, services):
    """Provision the fixture and persist each completed phase in the aggregate receipt."""
    source_revision = (os.environ['DIST_HARNESS_REVISION'] if args.inside_container
                       else run(['git', 'rev-parse', 'HEAD'], capture_output=True).stdout.strip())
    for relative in ('config', 'locales'):
        (private / relative).symlink_to(SERVER / relative, target_is_directory=True)
    database, env = storage_env(args, private, services.database_url, services.redis_url)
    postgres_settings = json.loads(sql(database, """
        SELECT json_object_agg(name, current_setting(name)) FROM pg_settings
        WHERE name IN ('fsync', 'synchronous_commit', 'track_wal_io_timing', 'wal_sync_method',
                       'checkpoint_timeout', 'checkpoint_completion_target', 'max_wal_size')
    """))
    environment = {
        'architecture': os.uname().machine,
        'logicalCpus': os.cpu_count(),
        'postgresVersion': sql(database, 'SHOW server_version;'),
        'redisVersion': redis_info(services.redis_cli, 'server', 'redis_version'),
        'k6Version': run([args.k6, 'version'], capture_output=True).stdout.strip(),
        'serverBinarySha256': hashlib.sha256(args.server.read_bytes()).hexdigest(),
        'harnessSha256': hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        'workloadSha256': hashlib.sha256((PERF / 'dist.js').read_bytes()).hexdigest(),
    }
    receipt = seed_sample(args, private, env)
    prefix = f'dist-perf-{secrets.token_hex(6)}:'
    # Bring up API workers before creating the bulk distribution-only tenants.
    with start_servers(args, private, env, prefix) as servers:
        fixture = seed_fixture(private, database, receipt)
        schedule = benchmark_phases(args.cold_seconds, args.warmup_seconds, args.warm_seconds, args.phase)
        phases = {}
        for phase, duration in schedule:
            print(f'Running {phase} distribution phase for {duration}s at scale {args.scale}', flush=True)
            phases[phase] = run_phase(args, private, database, services, servers, prefix,
                                      fixture, phase, duration)
            write_json(args.output / 'receipt.json', {
                'harnessRevision': source_revision,
                'environment': environment,
                'fixture': COUNTS, 'rateScale': args.scale, 'apiProcesses': 3,
                'databaseServices': 'docker',
                'postgresSettings': postgres_settings,
                'networkTopology': 'shared-loopback' if args.inside_container else 'published-ports',
                'scheduledPhases': dict(schedule),
                'phases': phases,
            })
            print(f'Completed {phase}: {json.dumps(phases[phase])}', flush=True)


if __name__ == '__main__':
    main()
