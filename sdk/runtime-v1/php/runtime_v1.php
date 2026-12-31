<?php
declare(strict_types=1);

/**
 * Zero-dependency PHP 8.3+ helper for authoring lekalo/runtime/v1 runtimes and services.
 */

namespace Lekalo\RuntimeV1;

use RuntimeException;
use stdClass;
use Throwable;

const PROTOCOL = 'lekalo/runtime/v1';
const RULES_API = 'lekalo/contract-rules/v1';
const MAX_REQUEST_BYTES = 8 * 1024 * 1024;
const MAX_LIST_ITEMS = 128;

final class RuntimeProtocolError extends RuntimeException
{
    public readonly string $errorCode;

    public function __construct(string $errorCode, ?string $message = null, ?Throwable $previous = null)
    {
        parent::__construct($message ?? $errorCode, 0, $previous);
        $this->errorCode = $errorCode;
    }
}

function is_valid_token(mixed $value): bool
{
    return is_string($value) && preg_match('/^[A-Za-z0-9._\/@-]{1,128}$/D', $value) === 1;
}

function is_valid_request_id(mixed $value): bool
{
    return is_string($value) && preg_match('/^sha256:[a-f0-9]{64}$/D', $value) === 1;
}

function is_valid_semver(mixed $value): bool
{
    return is_string($value)
        && preg_match(
            '/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(?<pre>[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/D',
            $value,
            $matches
        ) === 1
        && preg_match('/(?:^|\.)0[0-9]+(?:\.|$)/D', $matches['pre'] ?? '') === 0;
}

/**
 * @return array<int, int>|null
 */
function parse_numeric_version(mixed $value): ?array
{
    if (!is_string($value)) {
        return null;
    }
    if (preg_match('/^(0|[1-9]\d*)(?:\.(0|[1-9]\d*))?(?:\.(0|[1-9]\d*))?$/D', $value, $matches) !== 1) {
        return null;
    }
    $parts = [];
    for ($i = 1; $i <= 3; ++$i) {
        if (!isset($matches[$i]) || $matches[$i] === '') {
            break;
        }
        $n = filter_var($matches[$i], FILTER_VALIDATE_INT);
        if ($n === false) {
            return null;
        }
        $parts[] = $n;
    }
    return $parts;
}

/**
 * @param array{0:int|float, 1:int|float, 2:int|float} $a
 * @param array{0:int|float, 1:int|float, 2:int|float} $b
 */
function compare_tuples(array $a, array $b): int
{
    for ($i = 0; $i < 3; ++$i) {
        if ($a[$i] < $b[$i]) {
            return -1;
        }
        if ($a[$i] > $b[$i]) {
            return 1;
        }
    }
    return 0;
}

/**
 * @return array{versions: ?array<string, true>, min: ?array<int, int>, max: ?array<int, int>, require_minor: bool}|null
 */
function normalize_target_versions(mixed $spec): ?array
{
    if ($spec === null) {
        return null;
    }
    if (is_array($spec) && array_is_list($spec)) {
        if ($spec === []) {
            throw new RuntimeProtocolError('config-target-versions', 'target_versions list must not be empty');
        }
        $set = [];
        foreach ($spec as $item) {
            if (!is_valid_token($item)) {
                throw new RuntimeProtocolError('config-target-versions', 'target_versions list must contain valid tokens');
            }
            $set[$item] = true;
        }
        return ['versions' => $set, 'min' => null, 'max' => null, 'require_minor' => false];
    }
    if (!is_array($spec)) {
        throw new RuntimeProtocolError('config-target-versions', 'target_versions must be a list or {min, max, versions} array');
    }
    foreach (array_keys($spec) as $key) {
        if (!in_array($key, ['versions', 'min', 'max'], true)) {
            throw new RuntimeProtocolError('config-target-versions', 'unknown target_versions key: ' . (string) $key);
        }
    }
    $versions = null;
    if (array_key_exists('versions', $spec) && $spec['versions'] !== null) {
        $raw = $spec['versions'];
        if (!is_array($raw) || !array_is_list($raw) || $raw === []) {
            throw new RuntimeProtocolError('config-target-versions', 'target_versions.versions must be a non-empty list');
        }
        $versions = [];
        foreach ($raw as $item) {
            if (!is_valid_token($item)) {
                throw new RuntimeProtocolError('config-target-versions', 'invalid token in target_versions.versions');
            }
            $versions[$item] = true;
        }
    }
    $min = null;
    if (array_key_exists('min', $spec) && $spec['min'] !== null) {
        $min = parse_numeric_version($spec['min']);
        if ($min === null) {
            throw new RuntimeProtocolError('config-target-versions', 'invalid target_versions.min');
        }
    }
    $max = null;
    if (array_key_exists('max', $spec) && $spec['max'] !== null) {
        $max = parse_numeric_version($spec['max']);
        if ($max === null) {
            throw new RuntimeProtocolError('config-target-versions', 'invalid target_versions.max');
        }
    }
    if ($versions === null && $min === null && $max === null) {
        throw new RuntimeProtocolError('config-target-versions', 'target_versions must specify versions, min, or max');
    }
    if ($min !== null && $max !== null) {
        $lower = [$min[0], $min[1] ?? 0, $min[2] ?? 0];
        $upper = [$max[0], $max[1] ?? INF, $max[2] ?? INF];
        if (compare_tuples($lower, $upper) > 0) {
            throw new RuntimeProtocolError('config-target-versions', 'target_versions.min exceeds target_versions.max');
        }
    }
    $requireMinor = ($min !== null && count($min) >= 2) || ($max !== null && count($max) >= 2);
    return ['versions' => $versions, 'min' => $min, 'max' => $max, 'require_minor' => $requireMinor];
}

/**
 * @param array{versions: ?array<string, true>, min: ?array<int, int>, max: ?array<int, int>, require_minor: bool} $matcher
 */
function match_target_version(array $matcher, mixed $version): bool
{
    if (!is_valid_token($version)) {
        return false;
    }
    if ($matcher['versions'] !== null && isset($matcher['versions'][$version])) {
        return true;
    }
    if ($matcher['min'] !== null || $matcher['max'] !== null) {
        $parsed = parse_numeric_version($version);
        if ($parsed === null) {
            return false;
        }
        if ($matcher['require_minor'] && count($parsed) < 2) {
            return false;
        }
        $value = [$parsed[0], $parsed[1] ?? 0, $parsed[2] ?? 0];
        if ($matcher['min'] !== null) {
            $lower = [$matcher['min'][0], $matcher['min'][1] ?? 0, $matcher['min'][2] ?? 0];
            if (compare_tuples($value, $lower) < 0) {
                return false;
            }
        }
        if ($matcher['max'] !== null) {
            $upper = [$matcher['max'][0], $matcher['max'][1] ?? INF, $matcher['max'][2] ?? INF];
            if (compare_tuples($value, $upper) > 0) {
                return false;
            }
        }
        return true;
    }
    return false;
}

function supports_target_version(mixed $spec, string $version): bool
{
    $matcher = normalize_target_versions($spec);
    return $matcher !== null && match_target_version($matcher, $version);
}

function matches_php_runtime(string $version, ?string $phpVersion = null): bool
{
    if ($phpVersion === null) {
        $accepted = [PHP_MAJOR_VERSION . '.' . PHP_MINOR_VERSION, PHP_VERSION];
        return in_array($version, $accepted, true);
    }
    $parts = explode('.', $phpVersion);
    $accepted = [$phpVersion];
    if (count($parts) >= 2) {
        $accepted[] = $parts[0] . '.' . $parts[1];
    }
    return in_array($version, $accepted, true);
}

/**
 * @param array<string, mixed>|stdClass $facts
 * @return array{state: 'complete', facts: stdClass}
 */
function complete_result(array|stdClass $facts = []): array
{
    return ['state' => 'complete', 'facts' => normalize_json_object($facts, 'check-result-invalid')];
}

/**
 * @return array{state: 'partial', facts: stdClass}
 */
function partial_result(): array
{
    return ['state' => 'partial', 'facts' => new stdClass()];
}

function normalize_json_object(mixed $value, string $errorCode): stdClass
{
    if ($value instanceof stdClass) {
        return $value;
    }
    if (!is_array($value)) {
        throw new RuntimeProtocolError($errorCode, 'expected JSON object');
    }
    if ($value === []) {
        return new stdClass();
    }
    if (array_is_list($value)) {
        throw new RuntimeProtocolError($errorCode, 'expected JSON object, got list');
    }
    $obj = new stdClass();
    foreach ($value as $key => $entry) {
        $obj->{(string) $key} = $entry;
    }
    return $obj;
}

/**
 * @return array<int, string>
 */
function normalize_token_list(mixed $values, string $fieldName): array
{
    if (!is_array($values) || !array_is_list($values)) {
        throw new RuntimeProtocolError("config-{$fieldName}", "{$fieldName} must be a list");
    }
    if (count($values) > MAX_LIST_ITEMS) {
        throw new RuntimeProtocolError("config-{$fieldName}", "{$fieldName} exceeds " . MAX_LIST_ITEMS . ' items');
    }
    $seen = [];
    $out = [];
    foreach ($values as $item) {
        if (!is_valid_token($item)) {
            throw new RuntimeProtocolError("config-{$fieldName}", "invalid token in {$fieldName}");
        }
        if (isset($seen[$item])) {
            throw new RuntimeProtocolError("config-{$fieldName}", "duplicate token in {$fieldName}: {$item}");
        }
        $seen[$item] = true;
        $out[] = $item;
    }
    return $out;
}

/**
 * @return array{state: string, facts: stdClass}|null
 */
function validate_check_result(mixed $value): ?array
{
    if ($value instanceof stdClass) {
        $value = get_object_vars($value);
    }
    if (!is_array($value)) {
        return null;
    }
    $keys = array_keys($value);
    sort($keys);
    if ($keys !== ['facts', 'state']) {
        return null;
    }
    $state = $value['state'];
    if ($state !== 'complete' && $state !== 'partial') {
        return null;
    }
    try {
        $facts = normalize_json_object($value['facts'], 'check-result-invalid');
    } catch (RuntimeProtocolError) {
        return null;
    }
    if ($state === 'complete') {
        $normalized = new stdClass();
        foreach (get_object_vars($facts) as $pkgId => $pkgFacts) {
            try {
                $normalized->{$pkgId} = normalize_json_object($pkgFacts, 'check-result-invalid');
            } catch (RuntimeProtocolError) {
                return null;
            }
        }
        $facts = $normalized;
    }
    return ['state' => $state, 'facts' => $facts];
}

final class Runtime
{
    private string $id;
    private string $version;
    /** @var array<int, string> */
    private array $capabilities;
    /** @var array<int, string> */
    private array $rulesApi;
    /** @var array<int, string> */
    private array $bindingApis;
    /** @var array<int, string> */
    private array $operations;
    /** @var array{versions: ?array<string, true>, min: ?array<int, int>, max: ?array<int, int>, require_minor: bool}|null */
    private ?array $targetMatcher;
    /** @var callable|null */
    private $targetVersionFn;
    /** @var callable|null */
    private $checkFn;
    /** @var array<string, callable> */
    private array $opHandlers = [];

    /**
     * @param array<string, mixed> $options
     */
    public function __construct(array $options)
    {
        $id = $options['id'] ?? null;
        $version = $options['version'] ?? null;
        if (!is_valid_token($id)) {
            throw new RuntimeProtocolError('config-id', 'id must be a valid runtime token');
        }
        if (!is_valid_semver($version)) {
            throw new RuntimeProtocolError('config-version', 'version must be a valid semver string');
        }

        $check = $options['check'] ?? null;
        if ($check !== null && !is_callable($check)) {
            throw new RuntimeProtocolError('config-check', 'check must be callable');
        }

        $targetVersions = $options['target_versions'] ?? null;
        $targetVersion = $options['target_version'] ?? null;
        if ($targetVersion !== null && !is_callable($targetVersion)) {
            throw new RuntimeProtocolError('config-target-version', 'target_version must be callable');
        }
        if ($targetVersions !== null && $targetVersion !== null) {
            throw new RuntimeProtocolError('config-target-version', 'specify either target_versions or target_version, not both');
        }

        $operations = $options['operations'] ?? [];
        if (!is_array($operations)) {
            throw new RuntimeProtocolError('config-operations', 'operations must be an array map');
        }

        $this->id = $id;
        $this->version = $version;
        $this->capabilities = normalize_token_list($options['capabilities'] ?? [], 'capabilities');
        $defaultRulesApi = $check !== null ? [RULES_API] : [];
        $this->rulesApi = normalize_token_list(
            array_key_exists('rules_api', $options) && $options['rules_api'] !== null
                ? $options['rules_api']
                : $defaultRulesApi,
            'rules_api'
        );
        $this->bindingApis = array_key_exists('binding_apis', $options) && $options['binding_apis'] !== null
            ? normalize_token_list($options['binding_apis'], 'binding_apis')
            : [];
        $this->targetMatcher = normalize_target_versions($targetVersions);
        $this->targetVersionFn = $targetVersion;
        $this->checkFn = $check;

        $advertised = [];
        if ($check !== null) {
            $advertised[] = 'check';
        }
        if ($this->targetMatcher !== null || $this->targetVersionFn !== null) {
            $advertised[] = 'target.version';
        }
        foreach ($operations as $opName => $handler) {
            if (!is_string($opName) || !is_valid_token($opName) || $opName === 'describe') {
                throw new RuntimeProtocolError('config-operations', 'invalid or reserved operation name');
            }
            if (!is_callable($handler)) {
                throw new RuntimeProtocolError('config-operations', "operation handler must be callable: {$opName}");
            }
            if (in_array($opName, $advertised, true)) {
                throw new RuntimeProtocolError('config-operations', "duplicate operation registration: {$opName}");
            }
            $advertised[] = $opName;
            $this->opHandlers[$opName] = $handler;
        }
        if (count($advertised) > MAX_LIST_ITEMS) {
            throw new RuntimeProtocolError('config-operations', 'operations exceed ' . MAX_LIST_ITEMS . ' items');
        }
        $this->operations = $advertised;
    }

    /**
     * @return array<string, mixed>
     */
    public function describe(): array
    {
        $desc = [
            'id' => $this->id,
            'version' => $this->version,
            'rules_api' => array_values($this->rulesApi),
            'capabilities' => array_values($this->capabilities),
            'operations' => array_values($this->operations),
        ];
        if ($this->bindingApis !== []) {
            $desc['binding_apis'] = array_values($this->bindingApis);
        }
        return $desc;
    }

    /**
     * @return array{protocol: string, request_id: string, result: mixed}
     */
    public function handleRequest(mixed $request): array
    {
        if (!($request instanceof stdClass)) {
            throw new RuntimeProtocolError('request-invalid', 'request must be a JSON object');
        }
        $vars = get_object_vars($request);
        $keys = array_keys($vars);
        sort($keys);
        if ($keys !== ['input', 'operation', 'protocol', 'request_id']) {
            throw new RuntimeProtocolError(
                'request-invalid',
                'request must contain exact keys protocol, request_id, operation, and input'
            );
        }
        if ($vars['protocol'] !== PROTOCOL) {
            throw new RuntimeProtocolError('protocol-unsupported', 'unsupported protocol');
        }
        $requestId = $vars['request_id'];
        if (!is_valid_request_id($requestId)) {
            throw new RuntimeProtocolError('request-id-invalid', 'request_id must match sha256:<64 lowercase hex>');
        }
        $operation = $vars['operation'];
        if (!is_valid_token($operation)) {
            throw new RuntimeProtocolError('operation-invalid', 'operation must be a valid token');
        }
        $input = $vars['input'];
        if (!($input instanceof stdClass)) {
            throw new RuntimeProtocolError('input-invalid', 'input must be a JSON object');
        }

        if ($operation === 'describe') {
            $result = $this->describe();
        } elseif ($operation === 'target.version' && ($this->targetMatcher !== null || $this->targetVersionFn !== null)) {
            $requestedVersion = $input->version ?? null;
            if (!is_valid_token($requestedVersion)) {
                throw new RuntimeProtocolError('target-version-invalid', 'target.version input must include a valid version string');
            }
            $supported = $this->targetVersionFn !== null
                ? ($this->targetVersionFn)($requestedVersion)
                : match_target_version($this->targetMatcher, $requestedVersion);
            if (!is_bool($supported)) {
                throw new RuntimeProtocolError('target-version-invalid', 'target_version handler must return bool');
            }
            $result = ['version' => $requestedVersion, 'supported' => $supported];
        } elseif ($operation === 'check' && $this->checkFn !== null) {
            try {
                $files = $input->files ?? null;
                $rules = $input->rules ?? null;
                $component = $input->component ?? null;
                $targetVer = $input->target_version ?? null;
                if (
                    !is_array($files) || !array_is_list($files)
                    || !is_array($rules) || !array_is_list($rules)
                    || ($component !== null && !is_string($component))
                    || ($targetVer !== null && !is_string($targetVer))
                ) {
                    $result = partial_result();
                } else {
                    $checked = ($this->checkFn)($input);
                    $result = validate_check_result($checked) ?? partial_result();
                }
            } catch (Throwable) {
                $result = partial_result();
            }
        } elseif (isset($this->opHandlers[$operation])) {
            $rawResult = ($this->opHandlers[$operation])($input);
            $result = normalize_json_object($rawResult, 'result-invalid');
        } else {
            throw new RuntimeProtocolError('operation-unsupported', "unsupported operation: {$operation}");
        }

        return [
            'protocol' => PROTOCOL,
            'request_id' => $requestId,
            'result' => $result,
        ];
    }

    /**
     * @return array{protocol: string, request_id: string, result: mixed}
     */
    public function handleBytes(string $rawBytes): array
    {
        if (strlen($rawBytes) > MAX_REQUEST_BYTES) {
            throw new RuntimeProtocolError('request-limit', 'request exceeds ' . MAX_REQUEST_BYTES . ' bytes');
        }
        try {
            $decoded = json_decode($rawBytes, false, 512, JSON_THROW_ON_ERROR);
        } catch (Throwable $exc) {
            throw new RuntimeProtocolError('request-json', 'request is not valid JSON', $exc);
        }
        return $this->handleRequest($decoded);
    }
}

/**
 * @param resource $stream
 */
function read_bounded_stream($stream, int $limit): string
{
    $buffer = '';
    $total = 0;
    while (!feof($stream)) {
        $remaining = $limit + 1 - $total;
        if ($remaining <= 0) {
            throw new RuntimeProtocolError('request-limit', "request exceeds {$limit} bytes");
        }
        $chunk = fread($stream, min(65536, $remaining));
        if ($chunk === false) {
            throw new RuntimeProtocolError('request-read', 'failed to read stdin');
        }
        if ($chunk === '') {
            continue;
        }
        $buffer .= $chunk;
        $total += strlen($chunk);
        if ($total > $limit) {
            throw new RuntimeProtocolError('request-limit', "request exceeds {$limit} bytes");
        }
    }
    return $buffer;
}

/**
 * @param array<string, mixed> $options
 * @param resource|null $stdin
 * @param resource|null $stdout
 * @return array{protocol: string, request_id: string, result: mixed}
 */
function serve_runtime(array $options, $stdin = null, $stdout = null): array
{
    $runtime = new Runtime($options);
    $in = $stdin ?? STDIN;
    $out = $stdout ?? STDOUT;
    $rawBytes = read_bounded_stream($in, MAX_REQUEST_BYTES);
    $response = $runtime->handleBytes($rawBytes);
    try {
        $encoded = json_encode($response, JSON_THROW_ON_ERROR | JSON_UNESCAPED_SLASHES);
    } catch (Throwable $exc) {
        throw new RuntimeProtocolError('response-json', 'failed to encode response JSON', $exc);
    }
    if (strlen($encoded) > MAX_REQUEST_BYTES) {
        throw new RuntimeProtocolError('response-limit', 'response exceeds ' . MAX_REQUEST_BYTES . ' bytes');
    }
    fwrite($out, $encoded);
    return $response;
}
