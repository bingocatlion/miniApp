import { configFromEnvironment, createImAuthHostServer } from './server.mjs';

const host = process.env.IM_HOST_BIND ?? '127.0.0.1';
const port = Number(process.env.IM_HOST_PORT ?? 4180);
if (host !== '127.0.0.1' && host !== '::1') {
  throw new Error('IM Auth host must bind to loopback; expose it through an authenticated reverse proxy');
}
if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('IM_HOST_PORT is invalid');

const server = createImAuthHostServer({ config: configFromEnvironment() });
server.listen(port, host);
server.on('listening', () => process.stdout.write(`IM Auth host listening on ${host}:${port}\n`));

for (const signal of ['SIGINT', 'SIGTERM']) {
  process.once(signal, () => server.close(() => process.exit(0)));
}
