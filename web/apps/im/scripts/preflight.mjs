import { statfs } from 'node:fs/promises';
import { execFile } from 'node:child_process';
import { homedir, tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

/** Reads byte counts for a volume without issuing any Docker commands. */
const statVolume = (location) => statfs(location, { bigint: true });

/** Carries a public filesystem report through local acceptance cleanup. */
export class LocalStorageError extends Error {
  constructor(report) {
    super(`Web IM 本地验收磁盘检查失败 ${JSON.stringify(report)}`);
    this.name = 'LocalStorageError';
    this.report = report;
  }
}

/** Measures the reserve shared by local startup and the active run. */
async function checkStorage(locations, minimumBytes, statFilesystem) {
  const volumes = [];
  for (const { path, minimumBytes: override } of locations) {
    const location = override === undefined ? { path } : { path, minimumBytes: override };
    const reserve = override === undefined ? minimumBytes : BigInt(override);
    try {
      const stats = await statFilesystem(path);
      const available = stats.bavail * stats.bsize;
      volumes.push({ ...location, availableBytes: String(available), ok: available >= reserve });
    } catch {
      volumes.push({ ...location, ok: false, reason: 'storage_unavailable' });
    }
  }
  if (volumes.some((volume) => volume.reason === 'storage_unavailable')) {
    return { ok: false, reason: 'storage_unavailable', volumes };
  }
  if (volumes.some((volume) => !volume.ok)) {
    return { ok: false, reason: 'insufficient_disk_space', volumes };
  }
  return { ok: true, volumes };
}

/** Resamples the same volumes and reserve immediately before starting another command. */
export async function recheckLocalStorage(preflight, statFilesystem = statVolume) {
  const { minimumBytes, volumes } = preflight;
  const report = await checkStorage(volumes, BigInt(minimumBytes), statFilesystem);
  return { ...report, minimumBytes };
}

/** Monitors the startup capacity requirement throughout one owned operation. */
export function watchLocalStorage(preflight, onFailure, { intervalMs = 2000, statFilesystem = statVolume } = {}) {
  let stopped = false;
  let reading = false;
  const timer = setInterval(async () => {
    if (stopped || reading) return;
    reading = true;
    const report = await recheckLocalStorage(preflight, statFilesystem);
    reading = false;
    if (stopped || report.ok) return;
    stop();
    onFailure(report);
  }, intervalMs);

  /** Stops new and in-flight samples from changing a completed operation. */
  function stop() {
    stopped = true;
    clearInterval(timer);
  }

  return stop;
}

/** Checks storage headroom before probing Docker for local acceptance. */
export async function checkLocalEnvironment({ paths, temporaryDirectory, minimumBytes, statFilesystem, probeDocker }) {
  const locations = [...new Set(paths)].map((path) => ({ path }));
  if (temporaryDirectory !== undefined && !paths.includes(temporaryDirectory)) {
    // Browser profiles and runtime receipts need runway, while small tmpfs mounts need not match the build reserve.
    locations.push({ path: temporaryDirectory, minimumBytes: String(1024n ** 3n) });
  }
  const storage = await checkStorage(locations, minimumBytes, statFilesystem);
  if (!storage.ok) return storage;
  const { volumes } = storage;
  try {
    const serverVersion = await probeDocker();
    return { ok: true, volumes, docker: { ok: true, serverVersion } };
  } catch {
    return { ok: false, reason: 'docker_unavailable', volumes, docker: { ok: false } };
  }
}

/** Runs a bounded daemon query; a running Desktop process alone is insufficient. */
async function probeLocalDocker() {
  const { stdout } = await promisify(execFile)('docker', ['info', '--format', '{{.ServerVersion}}'], {
    timeout: 5000, maxBuffer: 64 * 1024,
  });
  const version = stdout.trim();
  if (!version) throw new Error('Docker did not report a server version');
  return version;
}

/** Confirms the new Docker stack and build will address a local daemon. */
async function probeLocalSocketDocker() {
  const inheritedHost = process.env.DOCKER_CONTEXT ? undefined : process.env.DOCKER_HOST;
  const endpoint = inheritedHost ?? (await promisify(execFile)('docker',
    ['context', 'inspect', '--format', '{{.Endpoints.docker.Host}}'],
    { timeout: 5000, maxBuffer: 64 * 1024 })).stdout.trim();
  if (!endpoint.startsWith('unix:///') && !endpoint.startsWith('npipe:////./pipe/')) {
    throw new Error('Docker acceptance requires the local daemon socket');
  }
  return probeLocalDocker();
}

/** Finds the host files backing running Docker Desktop VMs without querying or starting Docker. */
async function dockerStoragePaths() {
  const configured = process.env.IM_DOCKER_DATA_PATH;
  if (configured !== undefined) return [configured];
  if (process.platform !== 'darwin') return ['/var/lib/docker'];

  let files = '';
  try {
    ({ stdout: files } = await promisify(execFile)('lsof', [
      '-nP', '-c', 'com.apple.Virtualization', '-c', 'com.docker', '-c', 'hyperkit', '-F', 'n',
    ], { timeout: 5000, maxBuffer: 1024 * 1024 }));
  } catch (error) {
    // An unmatched process selector can return status 1 and still include the VM's descriptors.
    if (error.code !== 1 || typeof error.stdout !== 'string' || error.stderr?.trim()) throw error;
    files = error.stdout;
  }
  const images = new Set(files.split('\n').filter((entry) => /^n\/.*\/Docker\.(?:raw|qcow2)$/.test(entry))
    .map((entry) => entry.slice(1)));
  return images.size ? [...images] : [path.join(homedir(), 'Library/Containers/com.docker.docker/Data')];
}

/** Inspects the workspace, Docker data and scratch storage without mutating local Docker data. */
export async function inspectLocalEnvironment({ requireLocalSocket = false } = {}) {
  const workspace = process.env.IM_PREFLIGHT_WORKSPACE ?? fileURLToPath(new URL('../../../..', import.meta.url));
  const minimumBytes = 20n * 1024n ** 3n;
  let dockerData;
  try {
    dockerData = await dockerStoragePaths();
  } catch {
    return { ok: false, reason: 'storage_unavailable', probe: 'docker_desktop_image',
      volumes: [], minimumBytes: String(minimumBytes) };
  }
  const report = await checkLocalEnvironment({
    paths: [workspace, ...dockerData], temporaryDirectory: tmpdir(), minimumBytes,
    statFilesystem: statVolume,
    probeDocker: requireLocalSocket ? probeLocalSocketDocker : probeLocalDocker,
  });
  return { ...report, minimumBytes: String(minimumBytes) };
}

/** Prints a machine-readable readiness receipt and preserves failure exit status. */
async function main() {
  const report = await inspectLocalEnvironment();
  process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
  process.exitCode = report.ok ? 0 : 1;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main();
}
