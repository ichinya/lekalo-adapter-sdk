const assert = require('node:assert/strict');
const {spawnSync} = require('node:child_process');
const test = require('node:test');

const protocol = 'lekalo/runtime/v1';
const requestId = 'sdk-test';
const sdk = require.resolve('../runtime/tree-sitter/index.cjs');
const entry = `
const {run} = require(process.argv[1]);
const extraConfig = process.argv[3] ? JSON.parse(process.argv[3]) : {};
const config = {id: 'example', version: '1', grammars: [], capabilities: ['example/v1'], ...extraConfig};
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

function invoke(operation, input, serviceOperations, extraConfig) {
  const args = ['-e', entry, sdk, JSON.stringify(serviceOperations) ?? 'legacy'];
  if (extraConfig !== undefined) args.push(JSON.stringify(extraConfig));
  return spawnSync(process.execPath, args, {
    input: JSON.stringify({protocol, request_id: requestId, operation, input}),
    encoding: 'utf8',
  });
}

function result(operation, input, operations, extraConfig) {
  const proc = invoke(operation, input, operations, extraConfig);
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

test('target_versions advertises target.version and evaluates token lists and semver bounds', () => {
  const listConfig = {target_versions: ['2021', '2024']};
  const desc = result('describe', {}, undefined, listConfig);
  assert.deepEqual(desc.operations, ['check', 'target.version']);
  assert.equal('binding_apis' in desc, false);
  assert.deepEqual(result('target.version', {version: '2024'}, undefined, listConfig), {version: '2024', supported: true});
  assert.deepEqual(result('target.version', {version: '2018'}, undefined, listConfig), {version: '2018', supported: false});
  assert.deepEqual(result('target.version', {version: '2024.0'}, undefined, listConfig), {version: '2024.0', supported: false});

  const rangeConfig = {target_versions: {min: '5.0', max: '5.8'}};
  assert.deepEqual(result('target.version', {version: '5.0'}, undefined, rangeConfig), {version: '5.0', supported: true});
  assert.deepEqual(result('target.version', {version: '5.8.3'}, undefined, rangeConfig), {version: '5.8.3', supported: true});
  assert.deepEqual(result('target.version', {version: '5.9'}, undefined, rangeConfig), {version: '5.9', supported: false});
  assert.deepEqual(result('target.version', {version: '4.9.9'}, undefined, rangeConfig), {version: '4.9.9', supported: false});
  assert.deepEqual(result('target.version', {version: '5'}, undefined, rangeConfig), {version: '5', supported: false});

  const hybridConfig = {target_versions: {versions: ['2021', '2024'], min: '1.75', max: '1.91'}};
  assert.deepEqual(result('target.version', {version: '2021'}, undefined, hybridConfig), {version: '2021', supported: true});
  assert.deepEqual(result('target.version', {version: '1.89.0'}, undefined, hybridConfig), {version: '1.89.0', supported: true});
  assert.deepEqual(result('target.version', {version: '1.74'}, undefined, hybridConfig), {version: '1.74', supported: false});

  const withService = result('describe', {}, ['managed.render'], rangeConfig);
  assert.deepEqual(withService.operations, ['check', 'target.version', 'managed.render']);

  const duplicateOp = invoke('describe', {}, ['target.version'], listConfig);
  assert.equal(duplicateOp.status, 1);
  assert.equal(duplicateOp.stderr, 'service-operation');

  for (const input of [{}, {version: ''}, {version: 2024}, {version: '2024', extra: true}]) {
    const badInput = invoke('target.version', input, undefined, listConfig);
    assert.equal(badInput.status, 1);
    assert.equal(badInput.stderr, 'target-version');
  }

  for (const invalid of [[], {}, {min: '5.9', max: '5.0'}, {min: 'bad'}, {extra: '1.0'}]) {
    const proc = invoke('describe', {}, undefined, {target_versions: invalid});
    assert.equal(proc.status, 1);
    assert.equal(proc.stderr, 'target-versions');
  }
});

test('binding_apis is opt-in and only emitted in describe when non-empty', () => {
  const empty = result('describe', {}, undefined, {binding_apis: []});
  assert.equal('binding_apis' in empty, false);
  assert.deepEqual(Object.keys(empty).sort(), ['capabilities', 'id', 'operations', 'rules_api', 'version']);

  const populated = result('describe', {}, undefined, {binding_apis: ['example.queries/v1']});
  assert.deepEqual(populated.binding_apis, ['example.queries/v1']);

  for (const invalid of ['bad', [''], ['dup/v1', 'dup/v1']]) {
    const proc = invoke('describe', {}, undefined, {binding_apis: invalid});
    assert.equal(proc.status, 1);
    assert.equal(proc.stderr, 'binding-apis');
  }
});
