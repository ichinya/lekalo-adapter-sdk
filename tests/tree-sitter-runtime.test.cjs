const assert = require('node:assert/strict');
const {spawnSync} = require('node:child_process');
const test = require('node:test');

const protocol = 'lekalo/runtime/v1';
const requestId = 'sdk-test';
const sdk = require.resolve('../runtime/tree-sitter/index.cjs');
const entry = `
const {run} = require(process.argv[1]);
const config = {id: 'example', version: '1', grammars: [], capabilities: ['example/v1']};
const extra = (pack, check) => ({check: check.id});
const service = process.argv[2] === 'legacy' ? undefined : {
  operations: JSON.parse(process.argv[2]),
  async handle(operation, input) { return {operation, input}; },
};
run(config, __dirname, extra, service).catch(error => {
  process.stderr.write(error.message);
  process.exitCode = 1;
});
`;

function invoke(operation, input, serviceOperations) {
  return spawnSync(process.execPath, ['-e', entry, sdk, JSON.stringify(serviceOperations) ?? 'legacy'], {
    input: JSON.stringify({protocol, request_id: requestId, operation, input}),
    encoding: 'utf8',
  });
}

function result(operation, input, operations) {
  const proc = invoke(operation, input, operations);
  assert.equal(proc.status, 0, proc.stderr);
  const reply = JSON.parse(proc.stdout);
  assert.deepEqual(Object.keys(reply).sort(), ['protocol', 'request_id', 'result']);
  assert.equal(reply.protocol, protocol);
  assert.equal(reply.request_id, requestId);
  return reply.result;
}

test('describe preserves the legacy response and advertises optional operations in order', () => {
  const legacy = {id: 'example', version: '1', operations: ['check'],
    capabilities: ['source.declarations/v1', 'source.matches/v1', 'example/v1'],
    rules_api: ['lekalo/contract-rules/v1']};
  assert.deepEqual(result('describe', {}), legacy);
  const operations = ['managed.render', 'managed.layout'];
  assert.deepEqual(result('describe', {}, operations), {...legacy, operations: ['check', ...operations]});
});

test('check keeps fact collection and partial results when a package adds a service', () => {
  const input = {files: [], rules: [{id: 'pack', rules: {requires: ['example/v1'], checks: [{id: 'probe'}]}}]};
  for (const operations of [undefined, ['managed.render']]) {
    assert.deepEqual(result('check', input, operations), {state: 'complete', facts: {pack: {probe: {check: 'probe'}}}});
    assert.deepEqual(result('check', {}, operations), {state: 'partial', facts: {}});
  }
});

test('only declared operations reach the optional handler', () => {
  const operation = 'managed.render';
  const input = {target: 'custom', artifacts: ['example']};
  assert.deepEqual(result(operation, input, [operation]), {operation, input});
  for (const operations of [undefined, ['managed.layout']]) {
    const proc = invoke(operation, input, operations);
    assert.equal(proc.status, 1);
    assert.equal(proc.stderr, 'operation');
    assert.equal(proc.stdout, '');
  }
});

test('rejects duplicate and reserved registrations before advertising them', () => {
  for (const operations of [['check'], ['describe'], ['one', 'one']]) {
    const proc = invoke('describe', {}, operations);
    assert.equal(proc.status, 1);
    assert.equal(proc.stderr, 'service-operation');
    assert.equal(proc.stdout, '');
  }
});
