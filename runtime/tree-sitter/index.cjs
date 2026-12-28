// Shared bounded syntax evidence for independent Lekalo language packages.
const {readFileSync} = require('node:fs');
const {join} = require('node:path');
const {Parser, Language, Query} = require('./tree-sitter.cjs');

async function evaluate(config, input, directory, extra) {
  await Parser.init({wasmBinary: readFileSync(join(__dirname, 'tree-sitter.wasm'))});
  const groups = new Map(), declarations = [], facts = {};
  try {
    for (const file of input.files) {
      const grammar = config.grammars.find(g => g.extensions.some(ext => file.path.endsWith(ext)));
      if (!grammar) continue;
      let group = groups.get(grammar.file);
      if (!group) {
        const language = await Language.load(readFileSync(join(directory, grammar.file)));
        const parser = new Parser();
        parser.setLanguage(language);
        group = {language, parser, trees: [], declarations: new Query(language, grammar.declarations)};
        groups.set(grammar.file, group);
      }
      const tree = group.parser.parse(file.content);
      if (!tree) throw Error('parse-incomplete');
      group.trees.push({path: file.path, tree});
      if (tree.rootNode.hasError) throw Error('syntax-incomplete');
      for (const capture of group.declarations.captures(tree.rootNode)) {
        declarations.push({path: file.path, kind: capture.name, name: capture.node.text});
        if (declarations.length > 10000) throw Error('declaration-limit');
      }
    }
    for (const pack of input.rules) {
      const values = {};
      for (const check of pack.rules.checks) {
        const queryText = pack.rules.bindings?.[config.id + '.queries/v1']?.[check.id];
        if (queryText !== undefined && pack.rules.requires.includes('source.matches/v1')) {
          const matches = [];
          for (const group of groups.values()) {
            const query = new Query(group.language, queryText);
            try {
              for (const {path, tree} of group.trees) {
                for (const capture of query.captures(tree.rootNode, {matchLimit: 10000})) {
                  matches.push({path, kind: capture.name, name: capture.node.text});
                  if (matches.length > 10000) throw Error('match-limit');
                }
                if (query.didExceedMatchLimit()) throw Error('match-limit');
              }
            } finally { query.delete(); }
          }
          values[check.id] = {matches};
        } else if (pack.rules.requires.length === 1 && pack.rules.requires[0] === 'source.declarations/v1') {
          values[check.id] = {declarations};
        } else if (extra) {
          values[check.id] = extra(pack, check, groups, input.rules);
        } else { throw Error('unsupported-facts'); }
      }
      facts[pack.id] = values;
    }
    return {state: 'complete', facts};
  } finally {
    for (const group of groups.values()) {
      for (const {tree} of group.trees) tree.delete();
      group.declarations.delete();
      group.parser.delete();
    }
  }
}

const NUMERIC_VERSION = /^(0|[1-9]\d*)(?:\.(0|[1-9]\d*))?(?:\.(0|[1-9]\d*))?$/;

function parseNumericVersion(value) {
  if (typeof value !== 'string') return null;
  const match = NUMERIC_VERSION.exec(value);
  if (!match) return null;
  const parts = [];
  for (let i = 1; i <= 3; i++) {
    if (match[i] === undefined) break;
    const n = Number(match[i]);
    if (!Number.isSafeInteger(n)) return null;
    parts.push(n);
  }
  return parts;
}

function compareTuples(a, b) {
  for (let i = 0; i < 3; i++) {
    if (a[i] < b[i]) return -1;
    if (a[i] > b[i]) return 1;
  }
  return 0;
}

function normalizeTargetVersions(spec) {
  if (spec === undefined) return null;
  if (Array.isArray(spec)) {
    if (spec.length === 0 || spec.some(v => typeof v !== 'string' || !v)) {
      throw Error('target-versions');
    }
    return {versions: new Set(spec), min: null, max: null, requireMinor: false};
  }
  if (!spec || typeof spec !== 'object') throw Error('target-versions');
  for (const key of Object.keys(spec)) {
    if (key !== 'versions' && key !== 'min' && key !== 'max') throw Error('target-versions');
  }
  let versions = null;
  if (spec.versions !== undefined) {
    if (!Array.isArray(spec.versions) || spec.versions.length === 0 || spec.versions.some(v => typeof v !== 'string' || !v)) {
      throw Error('target-versions');
    }
    versions = new Set(spec.versions);
  }
  let min = null;
  if (spec.min !== undefined) {
    min = parseNumericVersion(spec.min);
    if (!min) throw Error('target-versions');
  }
  let max = null;
  if (spec.max !== undefined) {
    max = parseNumericVersion(spec.max);
    if (!max) throw Error('target-versions');
  }
  if (versions === null && min === null && max === null) throw Error('target-versions');
  if (min !== null && max !== null) {
    const lower = [min[0], min[1] ?? 0, min[2] ?? 0];
    const upper = [max[0], max[1] ?? Infinity, max[2] ?? Infinity];
    if (compareTuples(lower, upper) > 0) throw Error('target-versions');
  }
  const requireMinor = (min !== null && min.length >= 2) || (max !== null && max.length >= 2);
  return {versions, min, max, requireMinor};
}

function matchTargetVersion(matcher, version) {
  if (typeof version !== 'string' || !version) return false;
  if (matcher.versions && matcher.versions.has(version)) return true;
  if (matcher.min !== null || matcher.max !== null) {
    const parsed = parseNumericVersion(version);
    if (!parsed) return false;
    if (matcher.requireMinor && parsed.length < 2) return false;
    const value = [parsed[0], parsed[1] ?? 0, parsed[2] ?? 0];
    if (matcher.min !== null) {
      const lower = [matcher.min[0], matcher.min[1] ?? 0, matcher.min[2] ?? 0];
      if (compareTuples(value, lower) < 0) return false;
    }
    if (matcher.max !== null) {
      const upper = [matcher.max[0], matcher.max[1] ?? Infinity, matcher.max[2] ?? Infinity];
      if (compareTuples(value, upper) > 0) return false;
    }
    return true;
  }
  return false;
}

function normalizeBindingApis(bindingApis) {
  if (bindingApis === undefined) return null;
  if (!Array.isArray(bindingApis)) throw Error('binding-apis');
  if (bindingApis.some(api => typeof api !== 'string' || !api)) throw Error('binding-apis');
  if (new Set(bindingApis).size !== bindingApis.length) throw Error('binding-apis');
  return bindingApis.length > 0 ? [...bindingApis] : null;
}

exports.supportsTargetVersion = function supportsTargetVersion(spec, version) {
  const matcher = normalizeTargetVersions(spec);
  return matcher !== null && matchTargetVersion(matcher, version);
};

exports.run = async function run(config, directory, extra, service) {
  const request = JSON.parse(readFileSync(0, 'utf8'));
  if (request.protocol !== 'lekalo/runtime/v1') throw Error('protocol');
  const targetVersions = normalizeTargetVersions(config.target_versions);
  const bindingApis = normalizeBindingApis(config.binding_apis);
  const operations = ['check'];
  if (targetVersions !== null) operations.push('target.version');
  if (service !== undefined) {
    if (!Array.isArray(service.operations) || typeof service.handle !== 'function') throw Error('service');
    for (const operation of service.operations) {
      if (typeof operation !== 'string' || !operation || operation === 'describe' || operations.includes(operation)) {
        throw Error('service-operation');
      }
      operations.push(operation);
    }
  }
  let result;
  if (request.operation === 'describe') {
    result = {id: config.id, version: config.version, operations,
      capabilities: ['source.declarations/v1', 'source.matches/v1', ...(config.capabilities || [])],
      rules_api: ['lekalo/contract-rules/v1']};
    if (bindingApis !== null) result.binding_apis = bindingApis;
  } else if (request.operation === 'target.version' && targetVersions !== null) {
    if (!request.input || typeof request.input !== 'object' || Object.keys(request.input).length !== 1 ||
        typeof request.input.version !== 'string' || !request.input.version) {
      throw Error('target-version');
    }
    result = {version: request.input.version, supported: matchTargetVersion(targetVersions, request.input.version)};
  } else if (request.operation === 'check') {
    try { result = await evaluate(config, request.input, directory, extra); }
    catch { result = {state: 'partial', facts: {}}; }
  } else if (operations.includes(request.operation)) {
    result = await service.handle(request.operation, request.input);
  } else { throw Error('operation'); }
  process.stdout.write(JSON.stringify({protocol: request.protocol, request_id: request.request_id, result}));
};
