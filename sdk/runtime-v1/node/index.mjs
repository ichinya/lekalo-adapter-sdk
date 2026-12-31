// Zero-dependency ESM helper for authoring lekalo/runtime/v1 runtimes and services.

export const PROTOCOL = 'lekalo/runtime/v1';
export const RULES_API = 'lekalo/contract-rules/v1';
export const MAX_REQUEST_BYTES = 8 * 1024 * 1024;

const TOKEN_RE = /^[A-Za-z0-9._/@-]{1,128}$/;
const REQUEST_ID_RE = /^sha256:[a-f0-9]{64}$/;
const SEMVER_RE = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(?<pre>[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;
const NUMERIC_VERSION_RE = /^(0|[1-9]\d*)(?:\.(0|[1-9]\d*))?(?:\.(0|[1-9]\d*))?$/;
const MAX_LIST_ITEMS = 128;

export class RuntimeProtocolError extends Error {
  constructor(code, message = code) {
    super(message);
    this.name = 'RuntimeProtocolError';
    this.code = code;
  }
}

function isPlainObject(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

export function isValidToken(value) {
  return typeof value === 'string' && TOKEN_RE.test(value);
}

export function isValidRequestId(value) {
  return typeof value === 'string' && REQUEST_ID_RE.test(value);
}

function isValidSemver(value) {
  if (typeof value !== 'string') return false;
  const match = SEMVER_RE.exec(value);
  return match !== null && !match.groups.pre?.split('.').some(id => /^0[0-9]+$/.test(id));
}

function parseNumericVersion(value) {
  if (typeof value !== 'string') return null;
  const match = NUMERIC_VERSION_RE.exec(value);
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
    if (spec.length === 0 || spec.some((v) => !isValidToken(v))) {
      throw new RuntimeProtocolError('config-target-versions', 'targetVersions array must contain non-empty valid tokens');
    }
    return { versions: new Set(spec), min: null, max: null, requireMinor: false };
  }
  if (!isPlainObject(spec)) {
    throw new RuntimeProtocolError('config-target-versions', 'targetVersions must be an array or {min, max, versions} object');
  }
  for (const key of Object.keys(spec)) {
    if (key !== 'versions' && key !== 'min' && key !== 'max') {
      throw new RuntimeProtocolError('config-target-versions', `unknown targetVersions key: ${key}`);
    }
  }
  let versions = null;
  if (spec.versions !== undefined) {
    if (!Array.isArray(spec.versions) || spec.versions.length === 0 || spec.versions.some((v) => !isValidToken(v))) {
      throw new RuntimeProtocolError('config-target-versions', 'targetVersions.versions must be a non-empty array of valid tokens');
    }
    versions = new Set(spec.versions);
  }
  let min = null;
  if (spec.min !== undefined) {
    min = parseNumericVersion(spec.min);
    if (!min) throw new RuntimeProtocolError('config-target-versions', `invalid targetVersions.min: ${spec.min}`);
  }
  let max = null;
  if (spec.max !== undefined) {
    max = parseNumericVersion(spec.max);
    if (!max) throw new RuntimeProtocolError('config-target-versions', `invalid targetVersions.max: ${spec.max}`);
  }
  if (versions === null && min === null && max === null) {
    throw new RuntimeProtocolError('config-target-versions', 'targetVersions must specify versions, min, or max');
  }
  if (min !== null && max !== null) {
    const lower = [min[0], min[1] ?? 0, min[2] ?? 0];
    const upper = [max[0], max[1] ?? Infinity, max[2] ?? Infinity];
    if (compareTuples(lower, upper) > 0) {
      throw new RuntimeProtocolError('config-target-versions', 'targetVersions.min exceeds targetVersions.max');
    }
  }
  const requireMinor = (min !== null && min.length >= 2) || (max !== null && max.length >= 2);
  return { versions, min, max, requireMinor };
}

function matchTargetVersion(matcher, version) {
  if (!isValidToken(version)) return false;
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

export function supportsTargetVersion(spec, version) {
  const matcher = normalizeTargetVersions(spec);
  return matcher !== null && matchTargetVersion(matcher, version);
}

export function completeResult(facts = {}) {
  if (!isPlainObject(facts)) {
    throw new RuntimeProtocolError('check-result-invalid', 'facts must be an object');
  }
  return { state: 'complete', facts };
}

export function partialResult() {
  return { state: 'partial', facts: {} };
}

function normalizeTokenList(values, fieldName) {
  if (!Array.isArray(values)) {
    throw new RuntimeProtocolError(`config-${fieldName}`, `${fieldName} must be an array`);
  }
  if (values.length > MAX_LIST_ITEMS) {
    throw new RuntimeProtocolError(`config-${fieldName}`, `${fieldName} exceeds ${MAX_LIST_ITEMS} items`);
  }
  const seen = new Set();
  const out = [];
  for (const item of values) {
    if (!isValidToken(item)) {
      throw new RuntimeProtocolError(`config-${fieldName}`, `invalid token in ${fieldName}: ${String(item)}`);
    }
    if (seen.has(item)) {
      throw new RuntimeProtocolError(`config-${fieldName}`, `duplicate token in ${fieldName}: ${item}`);
    }
    seen.add(item);
    out.push(item);
  }
  return out;
}

function validateCheckResult(result) {
  if (!isPlainObject(result)) return null;
  const keys = Object.keys(result);
  if (keys.length !== 2 || !Object.hasOwn(result, 'state') || !Object.hasOwn(result, 'facts')) {
    return null;
  }
  if (result.state !== 'complete' && result.state !== 'partial') return null;
  if (!isPlainObject(result.facts)) return null;
  if (result.state === 'complete') {
    for (const pkgFacts of Object.values(result.facts)) {
      if (!isPlainObject(pkgFacts)) return null;
    }
  }
  return { state: result.state, facts: result.facts };
}

export function createRuntime(options) {
  if (!isPlainObject(options)) {
    throw new RuntimeProtocolError('config-invalid', 'options must be an object');
  }
  const {
    id,
    version,
    capabilities = [],
    rulesApi,
    bindingApis,
    targetVersions,
    targetVersion,
    check,
    operations = {},
  } = options;

  if (!isValidToken(id)) {
    throw new RuntimeProtocolError('config-id', 'id must be a valid runtime token');
  }
  if (!isValidSemver(version)) {
    throw new RuntimeProtocolError('config-version', 'version must be a valid semver string');
  }
  if (check !== undefined && typeof check !== 'function') {
    throw new RuntimeProtocolError('config-check', 'check must be a function');
  }
  if (targetVersion !== undefined && typeof targetVersion !== 'function') {
    throw new RuntimeProtocolError('config-target-version', 'targetVersion must be a function');
  }
  if (targetVersions !== undefined && targetVersion !== undefined) {
    throw new RuntimeProtocolError('config-target-version', 'specify either targetVersions or targetVersion, not both');
  }
  if (!isPlainObject(operations)) {
    throw new RuntimeProtocolError('config-operations', 'operations must be a plain object map');
  }

  const normalizedCapabilities = normalizeTokenList(capabilities, 'capabilities');
  const normalizedRulesApi = normalizeTokenList(
    rulesApi !== undefined ? rulesApi : (check ? [RULES_API] : []),
    'rules_api',
  );
  const normalizedBindingApis = bindingApis !== undefined
    ? normalizeTokenList(bindingApis, 'binding_apis')
    : [];
  const targetMatcher = normalizeTargetVersions(targetVersions);

  const advertisedOperations = [];
  const opHandlers = new Map();

  if (check) {
    advertisedOperations.push('check');
  }
  if (targetMatcher !== null || targetVersion !== undefined) {
    advertisedOperations.push('target.version');
  }

  for (const [opName, handler] of Object.entries(operations)) {
    if (!isValidToken(opName) || opName === 'describe') {
      throw new RuntimeProtocolError('config-operations', `invalid or reserved operation name: ${opName}`);
    }
    if (typeof handler !== 'function') {
      throw new RuntimeProtocolError('config-operations', `operation handler must be a function: ${opName}`);
    }
    if (advertisedOperations.includes(opName)) {
      throw new RuntimeProtocolError('config-operations', `duplicate operation registration: ${opName}`);
    }
    advertisedOperations.push(opName);
    opHandlers.set(opName, handler);
  }

  if (advertisedOperations.length > MAX_LIST_ITEMS) {
    throw new RuntimeProtocolError('config-operations', `operations exceed ${MAX_LIST_ITEMS} items`);
  }

  function describe() {
    const desc = {
      id,
      version,
      rules_api: [...normalizedRulesApi],
      capabilities: [...normalizedCapabilities],
      operations: [...advertisedOperations],
    };
    if (normalizedBindingApis.length > 0) {
      desc.binding_apis = [...normalizedBindingApis];
    }
    return desc;
  }

  async function handleRequest(request) {
    if (!isPlainObject(request)) {
      throw new RuntimeProtocolError('request-invalid', 'request must be a JSON object');
    }
    const keys = Object.keys(request);
    if (
      keys.length !== 4
      || !Object.hasOwn(request, 'protocol')
      || !Object.hasOwn(request, 'request_id')
      || !Object.hasOwn(request, 'operation')
      || !Object.hasOwn(request, 'input')
    ) {
      throw new RuntimeProtocolError('request-invalid', 'request must contain exactly protocol, request_id, operation, and input');
    }
    if (request.protocol !== PROTOCOL) {
      throw new RuntimeProtocolError('protocol-unsupported', `unsupported protocol: ${String(request.protocol)}`);
    }
    if (!isValidRequestId(request.request_id)) {
      throw new RuntimeProtocolError('request-id-invalid', 'request_id must match sha256:<64 lowercase hex>');
    }
    if (!isValidToken(request.operation)) {
      throw new RuntimeProtocolError('operation-invalid', 'operation must be a valid token');
    }
    if (!isPlainObject(request.input)) {
      throw new RuntimeProtocolError('input-invalid', 'input must be a JSON object');
    }

    let result;
    if (request.operation === 'describe') {
      result = describe();
    } else if (request.operation === 'target.version' && (targetMatcher !== null || targetVersion !== undefined)) {
      const requestedVersion = request.input.version;
      if (!isValidToken(requestedVersion)) {
        throw new RuntimeProtocolError('target-version-invalid', 'target.version input must include a valid version string');
      }
      const supported = targetVersion !== undefined
        ? await targetVersion(requestedVersion)
        : matchTargetVersion(targetMatcher, requestedVersion);
      if (typeof supported !== 'boolean') {
        throw new RuntimeProtocolError('target-version-invalid', 'targetVersion handler must return a boolean');
      }
      result = { version: requestedVersion, supported };
    } else if (request.operation === 'check' && check !== undefined) {
      try {
        const input = request.input;
        if (!Array.isArray(input.files) || !Array.isArray(input.rules)) {
          result = partialResult();
        } else if (input.component !== undefined && typeof input.component !== 'string') {
          result = partialResult();
        } else if (input.target_version !== undefined && typeof input.target_version !== 'string') {
          result = partialResult();
        } else {
          const checked = await check(input);
          result = validateCheckResult(checked) ?? partialResult();
        }
      } catch {
        result = partialResult();
      }
    } else if (opHandlers.has(request.operation)) {
      result = await opHandlers.get(request.operation)(request.input);
      if (!isPlainObject(result)) {
        throw new RuntimeProtocolError('result-invalid', `operation ${request.operation} must return a JSON object`);
      }
    } else {
      throw new RuntimeProtocolError('operation-unsupported', `unsupported operation: ${request.operation}`);
    }

    return {
      protocol: PROTOCOL,
      request_id: request.request_id,
      result,
    };
  }

  async function handleBytes(rawBytes) {
    let bytes;
    if (typeof rawBytes === 'string') {
      bytes = Buffer.from(rawBytes, 'utf8');
    } else if (rawBytes instanceof Uint8Array) {
      bytes = rawBytes;
    } else {
      throw new RuntimeProtocolError('request-invalid', 'raw input must be string or Uint8Array');
    }
    if (bytes.byteLength > MAX_REQUEST_BYTES) {
      throw new RuntimeProtocolError('request-limit', `request exceeds ${MAX_REQUEST_BYTES} bytes`);
    }
    let text;
    try {
      text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    } catch {
      throw new RuntimeProtocolError('request-encoding', 'request is not valid UTF-8');
    }
    let parsed;
    try {
      parsed = JSON.parse(text);
    } catch {
      throw new RuntimeProtocolError('request-json', 'request is not valid JSON');
    }
    return handleRequest(parsed);
  }

  return { describe, handleRequest, handleBytes };
}

async function readBoundedStream(stream, limit) {
  const chunks = [];
  let total = 0;
  for await (const chunk of stream) {
    const buf = typeof chunk === 'string' ? Buffer.from(chunk, 'utf8') : Buffer.from(chunk);
    total += buf.byteLength;
    if (total > limit) {
      throw new RuntimeProtocolError('request-limit', `request exceeds ${limit} bytes`);
    }
    chunks.push(buf);
  }
  return Buffer.concat(chunks, total);
}

export async function serveRuntime(options, io = {}) {
  const runtime = createRuntime(options);
  const stdin = io.stdin ?? process.stdin;
  const stdout = io.stdout ?? process.stdout;
  const rawBytes = await readBoundedStream(stdin, MAX_REQUEST_BYTES);
  const response = await runtime.handleBytes(rawBytes);
  const encoded = JSON.stringify(response);
  if (Buffer.byteLength(encoded, 'utf8') > MAX_REQUEST_BYTES) {
    throw new RuntimeProtocolError('response-limit', `response exceeds ${MAX_REQUEST_BYTES} bytes`);
  }
  stdout.write(encoded);
  return response;
}
