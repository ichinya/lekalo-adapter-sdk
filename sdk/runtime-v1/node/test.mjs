import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { Readable } from 'node:stream';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import {
  MAX_REQUEST_BYTES,
  PROTOCOL,
  RULES_API,
  RuntimeProtocolError,
  completeResult,
  createRuntime,
  isValidRequestId,
  isValidToken,
  partialResult,
  serveRuntime,
  supportsTargetVersion,
} from './index.mjs';

const VALID_ID = 'sha256:' + 'a'.repeat(64);
const MODULE_URL = pathToFileURL(fileURLToPath(new URL('./index.mjs', import.meta.url))).href;

function req(operation, input = {}, overrides = {}) {
  return {
    protocol: PROTOCOL,
    request_id: VALID_ID,
    operation,
    input,
    ...overrides,
  };
}

test('runtime versions follow the shared SemVer cases', () => {
  const cases = JSON.parse(readFileSync(new URL('../semver-cases.json', import.meta.url), 'utf8'));
  const runtime = version => createRuntime({ id: 'demo', version, check: () => completeResult({}) });
  for (const version of cases.valid) assert.equal(runtime(version).describe().version, version);
  for (const version of cases.invalid) assert.throws(() => runtime(version), { code: 'config-version' }, version);
});

test('describe emits strict default fields and omits binding_apis unless opt-in non-empty', async () => {
  const runtime = createRuntime({
    id: 'example-runtime',
    version: '1.2.3',
    capabilities: ['http.routes/v1'],
    check: () => completeResult({}),
  });
  const reply = await runtime.handleRequest(req('describe'));
  assert.equal(reply.protocol, PROTOCOL);
  assert.equal(reply.request_id, VALID_ID);
  assert.deepEqual(Object.keys(reply.result).sort(), ['capabilities', 'id', 'operations', 'rules_api', 'version']);
  assert.deepEqual(reply.result, {
    id: 'example-runtime',
    version: '1.2.3',
    rules_api: [RULES_API],
    capabilities: ['http.routes/v1'],
    operations: ['check'],
  });

  const emptyBindingApis = createRuntime({
    id: 'example-runtime',
    version: '1.2.3',
    bindingApis: [],
    check: () => completeResult({}),
  });
  assert.equal('binding_apis' in emptyBindingApis.describe(), false);

  const withBindingApis = createRuntime({
    id: 'example-runtime',
    version: '1.2.3',
    bindingApis: ['example.router/v1'],
    check: () => completeResult({}),
  });
  assert.deepEqual(withBindingApis.describe().binding_apis, ['example.router/v1']);
});

test('service-only runtime defaults rules_api to [] and dispatches custom operations', async () => {
  const service = createRuntime({
    id: 'example-sql',
    version: '0.1.0',
    capabilities: ['sql/v1/sqlite/storage.compare-types'],
    operations: {
      'sql.dispatch': (input) => ({
        value: { dialect: input.dialect, equal: [true] },
      }),
    },
  });

  assert.deepEqual(service.describe(), {
    id: 'example-sql',
    version: '0.1.0',
    rules_api: [],
    capabilities: ['sql/v1/sqlite/storage.compare-types'],
    operations: ['sql.dispatch'],
  });

  const reply = await service.handleRequest(req('sql.dispatch', {
    dialect: 'sqlite',
    operation: 'storage.compare-types',
    input: { types: [{ declared: 'VARCHAR(64)', observed: 'VARCHAR(128)' }] },
  }));
  assert.deepEqual(reply.result, { value: { dialect: 'sqlite', equal: [true] } });
});

test('target.version supports token lists, semver bounds, and custom callbacks', async () => {
  assert.equal(supportsTargetVersion(['2021', '2024'], '2024'), true);
  assert.equal(supportsTargetVersion(['2021', '2024'], '2018'), false);
  assert.equal(supportsTargetVersion({ min: '5.0', max: '5.8' }, '5.8.4'), true);
  assert.equal(supportsTargetVersion({ min: '5.0', max: '5.8' }, '5.9.0'), false);
  assert.equal(supportsTargetVersion({ min: '5.0', max: '5.8' }, '5'), false);

  const bounded = createRuntime({
    id: 'ts-runtime',
    version: '0.2.0',
    targetVersions: { min: '5.0', max: '5.8' },
    check: () => completeResult({}),
  });
  assert.deepEqual(bounded.describe().operations, ['check', 'target.version']);
  assert.deepEqual((await bounded.handleRequest(req('target.version', { version: '5.4' }))).result, {
    version: '5.4',
    supported: true,
  });
  assert.deepEqual((await bounded.handleRequest(req('target.version', { version: '6.0' }))).result, {
    version: '6.0',
    supported: false,
  });

  const dynamic = createRuntime({
    id: 'dyn-runtime',
    version: '0.2.0',
    targetVersion: async (version) => version === '24.0',
    check: () => completeResult({}),
  });
  assert.deepEqual((await dynamic.handleRequest(req('target.version', { version: '24.0' }))).result, {
    version: '24.0',
    supported: true,
  });
  assert.deepEqual((await dynamic.handleRequest(req('target.version', { version: '22.0' }))).result, {
    version: '22.0',
    supported: false,
  });
});

test('check wraps exceptions and invalid shapes in a state: partial error boundary', async () => {
  const runtime = createRuntime({
    id: 'example-runtime',
    version: '1.0.0',
    capabilities: ['http.routes/v1'],
    check: (input) => {
      if (input.files.some((f) => f.content.includes('SYNTAX_ERROR'))) {
        throw new Error('parse failed');
      }
      if (input.component === 'malformed') {
        return { wrong: true };
      }
      const facts = {};
      for (const pack of input.rules) {
        facts[pack.id] = Object.fromEntries(
          pack.rules.checks.map((c) => [c.id, { routes: [{ method: 'GET', path: '/health' }] }]),
        );
      }
      return completeResult(facts);
    },
  });

  const ok = await runtime.handleRequest(req('check', {
    component: 'api',
    files: [{ path: 'app.js', digest: VALID_ID, content: 'get("/health")' }],
    rules: [{ id: 'http-pack', version: '1.0.0', digest: VALID_ID, rules: { schema: RULES_API, requires: ['http.routes/v1'], checks: [{ id: 'health', schema: {} }] } }],
  }));
  assert.deepEqual(ok.result, {
    state: 'complete',
    facts: { 'http-pack': { health: { routes: [{ method: 'GET', path: '/health' }] } } },
  });

  const thrown = await runtime.handleRequest(req('check', {
    component: 'api',
    files: [{ path: 'bad.js', digest: VALID_ID, content: 'SYNTAX_ERROR' }],
    rules: [],
  }));
  assert.deepEqual(thrown.result, partialResult());

  const badInput = await runtime.handleRequest(req('check', {}));
  assert.deepEqual(badInput.result, partialResult());

  const badReturn = await runtime.handleRequest(req('check', { component: 'malformed', files: [], rules: [] }));
  assert.deepEqual(badReturn.result, partialResult());
});

test('enforces protocol envelope, sha256 request_id, closed keys, and 8 MiB request limit', async () => {
  const runtime = createRuntime({
    id: 'example-runtime',
    version: '1.0.0',
    check: () => completeResult({}),
  });

  assert.equal(isValidRequestId(VALID_ID), true);
  assert.equal(isValidRequestId('sha256:ABCDEF' + '0'.repeat(58)), false);
  assert.equal(isValidRequestId('not-a-digest'), false);
  assert.equal(isValidToken('http.routes/v1'), true);
  assert.equal(isValidToken('bad token'), false);

  await assert.rejects(
    () => runtime.handleRequest(req('describe', {}, { protocol: 'lekalo/runtime/v2' })),
    (err) => err instanceof RuntimeProtocolError && err.code === 'protocol-unsupported',
  );
  await assert.rejects(
    () => runtime.handleRequest(req('describe', {}, { request_id: 'plain-id' })),
    (err) => err instanceof RuntimeProtocolError && err.code === 'request-id-invalid',
  );
  await assert.rejects(
    () => runtime.handleRequest({ ...req('describe'), extra: true }),
    (err) => err instanceof RuntimeProtocolError && err.code === 'request-invalid',
  );
  await assert.rejects(
    () => runtime.handleRequest(req('unknown.op')),
    (err) => err instanceof RuntimeProtocolError && err.code === 'operation-unsupported',
  );

  const oversized = Buffer.alloc(MAX_REQUEST_BYTES + 1, 0x20);
  await assert.rejects(
    () => runtime.handleBytes(oversized),
    (err) => err instanceof RuntimeProtocolError && err.code === 'request-limit',
  );

  let out = '';
  const stream = Readable.from([Buffer.alloc(MAX_REQUEST_BYTES + 1, 0x20)]);
  await assert.rejects(
    () => serveRuntime(
      { id: 'example-runtime', version: '1.0.0', check: () => completeResult({}) },
      { stdin: stream, stdout: { write(chunk) { out += chunk; } } },
    ),
    (err) => err instanceof RuntimeProtocolError && err.code === 'request-limit',
  );
  assert.equal(out, '');
});

test('serveRuntime works end-to-end over child-process stdin/stdout', () => {
  const script = `
    import { serveRuntime, completeResult } from ${JSON.stringify(MODULE_URL)};
    serveRuntime({
      id: 'cli-test-runtime',
      version: '0.1.0',
      capabilities: ['source.declarations/v1'],
      targetVersions: ['24.0'],
      check: () => completeResult({}),
    }).catch((err) => {
      process.stderr.write(err.code || err.message);
      process.exitCode = 1;
    });
  `;
  const proc = spawnSync(process.execPath, ['--input-type=module', '-e', script], {
    input: JSON.stringify(req('describe')),
    encoding: 'utf8',
  });
  assert.equal(proc.status, 0, proc.stderr);
  const parsed = JSON.parse(proc.stdout);
  assert.deepEqual(parsed, {
    protocol: PROTOCOL,
    request_id: VALID_ID,
    result: {
      id: 'cli-test-runtime',
      version: '0.1.0',
      rules_api: [RULES_API],
      capabilities: ['source.declarations/v1'],
      operations: ['check', 'target.version'],
    },
  });

  const rejected = spawnSync(process.execPath, ['--input-type=module', '-e', script], {
    input: JSON.stringify(req('describe', {}, { request_id: 'bad' })),
    encoding: 'utf8',
  });
  assert.equal(rejected.status, 1);
  assert.equal(rejected.stdout, '');
  assert.equal(rejected.stderr, 'request-id-invalid');
});
