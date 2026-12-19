// Local distribution load with verified response bodies and credential-free summaries.
import http from 'k6/http';
import crypto from 'k6/crypto';
import encoding from 'k6/encoding';
import exec from 'k6/execution';
import { SharedArray } from 'k6/data';
import { Counter, Rate, Trend } from 'k6/metrics';

const { origins, offsets, appsPerTenant, launch } = JSON.parse(open(__ENV.DIST_FIXTURE + '/config.json'));
const apps = new SharedArray('distribution apps', () => JSON.parse(open(__ENV.DIST_FIXTURE + '/apps.json')));
const tokens = new SharedArray('distribution tokens', () => JSON.parse(open(__ENV.DIST_FIXTURE + '/tokens.json')));
const launchDevices = new SharedArray('launch devices', () => JSON.parse(open(__ENV.DIST_FIXTURE + '/launch-devices.json')));
const manifestLatency = new Trend('manifest_ms', true);
const launchLatency = new Trend('launch_ms', true);
const manifestFailure = new Rate('manifest_error');
const launchFailure = new Rate('launch_error');
const manifestTransportFailure = new Rate('manifest_transport_error');
const launchTransportFailure = new Rate('launch_transport_error');
const signingKey = encoding.b64decode(launch.signingKey, 'rawurl');
const launchPath = '/v1/dist/launch:check';
const tenantCount = offsets.length - 1;
const hotTokens = 20;
const phase = __ENV.DIST_PHASE;
const duration = __ENV.DIST_DURATION;
const scale = Number(__ENV.DIST_SCALE || 1);
const manifestVuBufferMs = Number(__ENV.DIST_MANIFEST_VU_BUFFER_MS ?? 500);

if (origins.length !== 3 || !origins.every(origin => /^http:\/\/127\.0\.0\.1:[0-9]+$/.test(origin))) {
  throw new Error('The distribution fixture requires three loopback origins');
}
if (!['warm', 'cold'].includes(phase) || !(scale > 0 && scale <= 1)) {
  throw new Error('Invalid distribution workload');
}
if (!Number.isInteger(manifestVuBufferMs) || manifestVuBufferMs < 1 || manifestVuBufferMs > 3000) {
  throw new Error('Manifest VU buffer must be between 1 and 3000 ms');
}

// The arrival-rate executors keep their requested rate independent of latency.
function scenario(execName, requestsPerSecond) {
  const vuBufferMs = execName === 'launchCheck' ? 500 : manifestVuBufferMs;
  return {
    executor: 'constant-arrival-rate',
    exec: execName,
    rate: requestsPerSecond,
    timeUnit: '1s',
    duration,
    preAllocatedVUs: Math.max(20, Math.ceil(requestsPerSecond * vuBufferMs / 1000)),
    maxVUs: Math.max(50, requestsPerSecond * 3),
    gracefulStop: '10s',
  };
}

const workload = phase === 'cold' ? { cold: 300 } : { hot: 900, cold: 100, launch: 500 };
const configuredRates = Object.fromEntries(Object.entries(workload)
  .map(([name, rate]) => [name, Math.max(1, Math.round(rate * scale))]));
const handlers = { hot: 'hotManifest', cold: 'coldManifest', launch: 'launchCheck' };
const scenarios = Object.fromEntries(Object.entries(configuredRates)
  .map(([name, rate]) => [name, scenario(handlers[name], rate)]));
const diagnosticEnabled = __ENV.DIST_DIAGNOSTICS === '1';
const durationSeconds = Number(duration?.slice(0, -1));
if (diagnosticEnabled && (!/^\d+s$/.test(duration ?? '') || !Number.isSafeInteger(durationSeconds) || durationSeconds < 1)) {
  throw new Error('Distribution diagnostics require a positive duration in seconds');
}
const windowSeconds = Math.max(60, Math.ceil(durationSeconds / 30));
const windowCount = diagnosticEnabled ? Math.ceil(durationSeconds / windowSeconds) : 0;
const requests = diagnosticEnabled ? new Counter('dist_window_requests') : null;
const waiting = diagnosticEnabled ? new Trend('dist_window_waiting_ms', true) : null;
const transportErrors = diagnosticEnabled ? new Counter('dist_window_transport_errors') : null;
const transportCodes = ['1050', '1201', '1211', '1212', '1220', 'other'];

// A threshold registers a tagged submetric in k6's summary. These selectors only capture data.
const metricKey = (name, scenario, window, code) =>
  `${name}{workload:${scenario},window:${window}${code ? `,code:${code}` : ''}}`;
const diagnosticThresholds = {};
for (let window = 0; window < windowCount; window++) {
  for (const scenario of Object.keys(configuredRates)) {
    diagnosticThresholds[metricKey('dist_window_requests', scenario, window)] = ['count>=0'];
    diagnosticThresholds[metricKey('dist_window_waiting_ms', scenario, window)] = ['p(95)>=0'];
    for (const code of transportCodes) {
      diagnosticThresholds[metricKey('dist_window_transport_errors', scenario, window, code)] = ['count>=0'];
    }
  }
}

export const options = {
  scenarios,
  summaryTrendStats: ['count', 'p(50)', 'p(95)', 'p(99)'],
  systemTags: ['status', 'name', 'scenario', 'method', 'expected_response', 'error_code'],
  thresholds: diagnosticThresholds,
};

// Count malformed success envelopes as workload errors without logging their contents.
function responseData(response) {
  if (response.status !== 200) return null;
  try {
    const envelope = response.json();
    return envelope.code === 0 ? envelope.data : null;
  } catch (_) {
    return null;
  }
}

/** Record the start window and a bounded, credential-free transport error code. */
function observeRequest(scenario, startedAt, response) {
  const elapsedSeconds = (startedAt - exec.scenario.startTime) / 1000;
  const window = String(Math.max(0, Math.min(windowCount - 1, Math.floor(elapsedSeconds / windowSeconds))));
  const tags = { workload: scenario, window };
  requests.add(1, tags);
  waiting.add(response.timings.waiting, tags);
  if (response.status === 0) {
    const code = String(response.error_code);
    transportErrors.add(1, { ...tags, code: transportCodes.includes(code) ? code : 'other' });
  }
}

function manifest(hot) {
  const index = exec.scenario.iterationInTest;
  const tenant = index % tenantCount;
  const round = Math.floor(index / tenantCount);
  const appOffset = hot ? 0 : 1 + round % (appsPerTenant - 1);
  const tokenOffset = hot ? round % hotTokens : hotTokens + round % (offsets[tenant + 1] - offsets[tenant] - hotTokens);
  const origin = origins[(exec.vu.idInTest - 1) % origins.length];
  const app = apps[tenant * appsPerTenant + appOffset];
  const token = tokens[offsets[tenant] + tokenOffset];
  const startedAt = diagnosticEnabled ? Date.now() : 0;
  const response = http.get(`${origin}/v1/dist/apps/${app}/manifest?mt=${token}`, {
    tags: { name: 'dist.manifest.get' }, redirects: 0, timeout: '5s',
  });
  const data = responseData(response);
  manifestLatency.add(response.timings.duration);
  manifestFailure.add(typeof data?.packageUrl !== 'string');
  manifestTransportFailure.add(response.status === 0);
  if (diagnosticEnabled) observeRequest(hot ? 'hot' : 'cold', startedAt, response);
}

// Use the fixture's warm release and rotate devices within each tenant.
export function hotManifest() { manifest(true); }

// Visit each cold release before reusing a publish snapshot.
export function coldManifest() { manifest(false); }

function requestId(index) {
  const timestamp = Date.now().toString(16).padStart(12, '0');
  const suffix = index.toString(16).padStart(18, '0');
  return `${timestamp.slice(0, 8)}-${timestamp.slice(8)}-7${suffix.slice(0, 3)}-8${suffix.slice(3, 6)}-${suffix.slice(6)}`;
}

// Sign each launch for the actual enrolled fixture device with a fresh UUIDv7.
export function launchCheck() {
  const index = exec.scenario.iterationInTest;
  const origin = origins[(exec.vu.idInTest - 1) % origins.length];
  const payload = JSON.stringify({
    app_id: apps[0],
    device_key_ref: launchDevices[index % launchDevices.length],
    request_id: requestId(index),
  });
  const timestamp = String(Math.floor(Date.now() / 1000));
  const canonical = ['POST', launchPath, '', timestamp, crypto.sha256(payload, 'hex')].join('\n');
  const startedAt = diagnosticEnabled ? Date.now() : 0;
  const response = http.post(origin + launchPath, payload, {
    headers: {
      'Content-Type': 'application/json', 'X-Host-Key': launch.hostKey, 'X-Host-Ts': timestamp,
      'X-Host-Sign': crypto.hmac('sha256', signingKey, canonical, 'hex'),
      'X-Dimina-Version': '1.8.0',
    },
    tags: { name: 'dist.launch.check' }, redirects: 0, timeout: '5s',
  });
  const data = responseData(response);
  launchLatency.add(response.timings.duration);
  launchFailure.add(!(data?.allowed === true && data.app_id === apps[0] &&
    data.launch_ticket?.startsWith('mplt_')));
  launchTransportFailure.add(response.status === 0);
  if (diagnosticEnabled) observeRequest('launch', startedAt, response);
}

/** Summarize each bounded window without exporting individual requests or response text. */
function requestWindows(metrics) {
  return Array.from({ length: windowCount }, (_, window) => ({
    startSeconds: window * windowSeconds,
    endSeconds: Math.min((window + 1) * windowSeconds, durationSeconds),
    scenarios: Object.fromEntries(Object.keys(configuredRates).map((scenario) => {
      const byCode = transportCodes.map((code) => [code,
        metrics[metricKey('dist_window_transport_errors', scenario, window, code)]?.values.count ?? 0]);
      return [scenario, {
        requests: metrics[metricKey('dist_window_requests', scenario, window)]?.values.count ?? 0,
        waitingP95Ms: metrics[metricKey('dist_window_waiting_ms', scenario, window)]?.values['p(95)'] ?? null,
        transportErrorCounts: Object.fromEntries(byCode.filter(([, count]) => count > 0)),
      }];
    })),
  }));
}

// Emit only aggregate values. The fixture and bearer credentials never enter the report.
export function handleSummary({ metrics, state }) {
  function result(name) {
    const latency = metrics[name + '_ms']?.values;
    const errors = metrics[name + '_error']?.values;
    return latency ? {
      requests: latency.count,
      p50Ms: latency['p(50)'],
      p95Ms: latency['p(95)'],
      p99Ms: latency['p(99)'],
      failed: errors.passes,
      errorRate: errors.rate,
      transportErrors: metrics[name + '_transport_error'].values.passes,
    } : null;
  }
  return {
    [__ENV.DIST_SUMMARY]: JSON.stringify({
      manifest: result('manifest'), launch: result('launch'),
      droppedIterations: metrics.dropped_iterations?.values.count ?? 0,
      durationMs: state.testRunDurationMs,
      configuredRates,
      configuredVUs: Object.fromEntries(Object.entries(scenarios).map(([name, config]) => [name, {
        preAllocated: config.preAllocatedVUs, maximum: config.maxVUs,
      }])),
      peakActiveVUs: metrics.vus?.values.max ?? null,
      ...(diagnosticEnabled ? { requestWindows: requestWindows(metrics) } : {}),
    }),
  };
}
