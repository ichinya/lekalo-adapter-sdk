<?php
declare(strict_types=1);

require_once __DIR__ . '/runtime_v1.php';

use Lekalo\RuntimeV1\Runtime;
use Lekalo\RuntimeV1\RuntimeProtocolError;
use function Lekalo\RuntimeV1\complete_result;
use function Lekalo\RuntimeV1\is_valid_request_id;
use function Lekalo\RuntimeV1\is_valid_token;
use function Lekalo\RuntimeV1\is_valid_semver;
use function Lekalo\RuntimeV1\matches_php_runtime;
use function Lekalo\RuntimeV1\partial_result;
use function Lekalo\RuntimeV1\serve_runtime;
use function Lekalo\RuntimeV1\supports_target_version;
use const Lekalo\RuntimeV1\MAX_REQUEST_BYTES;
use const Lekalo\RuntimeV1\PROTOCOL;
use const Lekalo\RuntimeV1\RULES_API;

$validId = 'sha256:' . str_repeat('c', 64);
$passed = 0;

function assert_eq(mixed $actual, mixed $expected, string $label): void
{
    if ($actual !== $expected) {
        fwrite(STDERR, "FAIL {$label}: expected " . var_export($expected, true) . ", got " . var_export($actual, true) . "\n");
        exit(1);
    }
}

function assert_error_code(callable $fn, string $expectedCode, string $label): void
{
    try {
        $fn();
        fwrite(STDERR, "FAIL {$label}: expected RuntimeProtocolError({$expectedCode}), got no error\n");
        exit(1);
    } catch (RuntimeProtocolError $err) {
        assert_eq($err->errorCode, $expectedCode, $label);
    }
}

function encode_req(string $operation, array|stdClass $input = [], array $overrides = []): string
{
    global $validId;
    $req = array_merge([
        'protocol' => PROTOCOL,
        'request_id' => $validId,
        'operation' => $operation,
        'input' => $input === [] ? new stdClass() : $input,
    ], $overrides);
    return json_encode($req, JSON_THROW_ON_ERROR);
}

$cases = json_decode(file_get_contents(__DIR__ . '/../semver-cases.json'), true, flags: JSON_THROW_ON_ERROR);
foreach (['valid' => true, 'invalid' => false] as $group => $expected) {
    foreach ($cases[$group] as $version) {
        assert_eq(is_valid_semver($version), $expected, "SemVer $version");
    }
}
++$passed;

// 1. Describe emits strict default fields and omits binding_apis unless opt-in non-empty.
$rt = new Runtime([
    'id' => 'example-php',
    'version' => '0.3.0',
    'capabilities' => ['http.routes/v1'],
    'check' => static fn(stdClass $in): array => complete_result([]),
]);
$descReply = $rt->handleBytes(encode_req('describe'));
assert_eq($descReply['protocol'], PROTOCOL, 'describe protocol');
assert_eq($descReply['request_id'], $validId, 'describe request_id');
$descKeys = array_keys($descReply['result']);
sort($descKeys);
assert_eq($descKeys, ['capabilities', 'id', 'operations', 'rules_api', 'version'], 'describe exact keys');
assert_eq($descReply['result']['rules_api'], [RULES_API], 'describe rules_api');
assert_eq($descReply['result']['operations'], ['check'], 'describe operations');

$emptyBinding = new Runtime([
    'id' => 'example-php',
    'version' => '0.3.0',
    'binding_apis' => [],
    'check' => static fn(stdClass $in): array => complete_result([]),
]);
assert_eq(array_key_exists('binding_apis', $emptyBinding->describe()), false, 'empty binding_apis omitted');

$withBinding = new Runtime([
    'id' => 'example-php',
    'version' => '0.3.0',
    'binding_apis' => ['php.static-router/v1'],
    'check' => static fn(stdClass $in): array => complete_result([]),
]);
assert_eq($withBinding->describe()['binding_apis'], ['php.static-router/v1'], 'opt-in binding_apis');
++$passed;

// 2. Service-only runtime defaults rules_api to [] and dispatches custom operations.
$svc = new Runtime([
    'id' => 'php-sql',
    'version' => '1.0.0',
    'capabilities' => ['sql/v1/mysql/storage.compare-types'],
    'operations' => [
        'sql.dispatch' => static fn(stdClass $in): array => ['value' => ['dialect' => $in->dialect]],
    ],
]);
assert_eq($svc->describe()['rules_api'], [], 'service rules_api');
assert_eq($svc->describe()['operations'], ['sql.dispatch'], 'service operations');
$sqlReply = $svc->handleBytes(encode_req('sql.dispatch', ['dialect' => 'mysql', 'operation' => 'storage.compare-types', 'input' => new stdClass()]));
$sqlJson = json_decode(json_encode($sqlReply, JSON_THROW_ON_ERROR), true, 512, JSON_THROW_ON_ERROR);
assert_eq($sqlJson['result'], ['value' => ['dialect' => 'mysql']], 'sql.dispatch result');
++$passed;

// 3. target.version supports token lists, semver bounds, and custom callbacks.
assert_eq(supports_target_version(['8.3', '8.4'], '8.4'), true, 'list match');
assert_eq(supports_target_version(['8.3', '8.4'], '8.2'), false, 'list miss');
assert_eq(supports_target_version(['min' => '8.2', 'max' => '8.4'], '8.4.28'), true, 'range minor match');
assert_eq(supports_target_version(['min' => '8.2', 'max' => '8.4'], '8.5.0'), false, 'range above max');
assert_eq(supports_target_version(['min' => '8.2', 'max' => '8.4'], '8'), false, 'range requires minor');
assert_eq(matches_php_runtime('8.4', '8.4.28'), true, 'php major.minor');
assert_eq(matches_php_runtime('8.4.28', '8.4.28'), true, 'php full');
assert_eq(matches_php_runtime('8.3', '8.4.28'), false, 'php mismatch');

$verRt = new Runtime([
    'id' => 'php-ver',
    'version' => '0.3.0',
    'target_versions' => ['min' => '8.2', 'max' => '8.4'],
    'check' => static fn(stdClass $in): array => complete_result([]),
]);
assert_eq($verRt->describe()['operations'], ['check', 'target.version'], 'target.version advertised');
assert_eq($verRt->handleBytes(encode_req('target.version', ['version' => '8.3.10']))['result'], ['version' => '8.3.10', 'supported' => true], 'target.version true');
assert_eq($verRt->handleBytes(encode_req('target.version', ['version' => '7.4']))['result'], ['version' => '7.4', 'supported' => false], 'target.version false');
++$passed;

// 4. check wraps exceptions and encodes empty facts as JSON object {} (never []).
$checkRt = new Runtime([
    'id' => 'php-check',
    'version' => '0.3.0',
    'check' => static function (stdClass $in): array {
        foreach ($in->files as $file) {
            if (str_contains($file->content, 'BAD')) {
                throw new RuntimeException('parse error');
            }
        }
        $facts = [];
        foreach ($in->rules as $pack) {
            $checks = [];
            foreach ($pack->rules->checks as $check) {
                $checks[$check->id] = ['routes' => [['method' => 'GET', 'path' => '/health']]];
            }
            $facts[$pack->id] = $checks;
        }
        return complete_result($facts);
    },
]);

$okCheck = $checkRt->handleBytes(encode_req('check', [
    'component' => 'app',
    'files' => [['path' => 'web.php', 'digest' => $validId, 'content' => '<?php']],
    'rules' => [[
        'id' => 'laravel-pack',
        'version' => '1.0.0',
        'digest' => $validId,
        'rules' => ['schema' => RULES_API, 'requires' => [], 'checks' => [['id' => 'health', 'schema' => new stdClass()]]],
    ]],
]));
$okJson = json_encode($okCheck, JSON_THROW_ON_ERROR | JSON_UNESCAPED_SLASHES);
assert_eq(str_contains($okJson, '"state":"complete"'), true, 'complete state');
assert_eq(str_contains($okJson, '"path":"/health"'), true, 'complete route fact');

$errCheck = $checkRt->handleBytes(encode_req('check', [
    'component' => 'app',
    'files' => [['path' => 'bad.php', 'digest' => $validId, 'content' => 'BAD']],
    'rules' => [],
]));
$errJson = json_encode($errCheck['result'], JSON_THROW_ON_ERROR);
assert_eq($errJson, '{"state":"partial","facts":{}}', 'partial facts serialized as JSON object');

$badInputCheck = $checkRt->handleBytes(encode_req('check', []));
assert_eq(json_encode($badInputCheck['result'], JSON_THROW_ON_ERROR), '{"state":"partial","facts":{}}', 'invalid check input -> partial');
++$passed;

// 5. Enforces protocol envelope, request_id, closed keys, and 8 MiB stream cap.
assert_eq(is_valid_request_id($validId), true, 'valid request_id');
assert_eq(is_valid_request_id('plain'), false, 'invalid request_id');
assert_eq(is_valid_token('http.routes/v1'), true, 'valid token');
assert_eq(is_valid_token('bad token'), false, 'invalid token');

assert_error_code(fn() => $rt->handleBytes(encode_req('describe', [], ['protocol' => 'lekalo/runtime/v2'])), 'protocol-unsupported', 'bad protocol');
assert_error_code(fn() => $rt->handleBytes(encode_req('describe', [], ['request_id' => 'bad'])), 'request-id-invalid', 'bad request_id');
assert_error_code(fn() => $rt->handleBytes(encode_req('describe', [], ['extra' => 1])), 'request-invalid', 'extra key');
assert_error_code(fn() => $rt->handleBytes(encode_req('unknown.op')), 'operation-unsupported', 'unknown op');
assert_error_code(fn() => $rt->handleBytes(str_repeat(' ', MAX_REQUEST_BYTES + 1)), 'request-limit', 'handleBytes 8 MiB limit');

$bigIn = fopen('php://temp', 'r+');
$bigOut = fopen('php://temp', 'r+');
fwrite($bigIn, str_repeat(' ', MAX_REQUEST_BYTES + 1));
rewind($bigIn);
assert_error_code(fn() => serve_runtime([
    'id' => 'example-php',
    'version' => '0.3.0',
    'check' => static fn(stdClass $in): array => complete_result([]),
], $bigIn, $bigOut), 'request-limit', 'serve_runtime 8 MiB limit');
rewind($bigOut);
assert_eq(stream_get_contents($bigOut), '', 'no stdout on error');
fclose($bigIn);
fclose($bigOut);
++$passed;

// 6. End-to-end stream serve_runtime check.
$in = fopen('php://temp', 'r+');
$out = fopen('php://temp', 'r+');
fwrite($in, encode_req('describe'));
rewind($in);
serve_runtime([
    'id' => 'cli-php',
    'version' => '0.1.0',
    'target_version' => static fn(string $v): bool => matches_php_runtime($v),
    'check' => static fn(stdClass $in): array => complete_result([]),
], $in, $out);
rewind($out);
$served = json_decode(stream_get_contents($out), true, 512, JSON_THROW_ON_ERROR);
assert_eq($served['protocol'], PROTOCOL, 'served protocol');
assert_eq($served['request_id'], $validId, 'served request_id');
assert_eq($served['result']['operations'], ['check', 'target.version'], 'served operations');
fclose($in);
fclose($out);
++$passed;

// 7. Subprocess stdin/stdout smoke check.
$helperPath = var_export(__DIR__ . '/runtime_v1.php', true);
$script = "require_once {$helperPath}; "
    . "try { Lekalo\\RuntimeV1\\serve_runtime(['id' => 'cli-php', 'version' => '0.1.0', "
    . "'check' => static fn(\\stdClass \$in): array => Lekalo\\RuntimeV1\\complete_result([])]); } "
    . "catch (Lekalo\\RuntimeV1\\RuntimeProtocolError \$e) { fwrite(STDERR, \$e->errorCode); exit(1); }";
$proc = proc_open(
    [PHP_BINARY, '-r', $script],
    [0 => ['pipe', 'r'], 1 => ['pipe', 'w'], 2 => ['pipe', 'w']],
    $pipes
);
assert_eq(is_resource($proc), true, 'proc_open ok');
fwrite($pipes[0], encode_req('describe'));
fclose($pipes[0]);
$stdout = stream_get_contents($pipes[1]);
$stderr = stream_get_contents($pipes[2]);
fclose($pipes[1]);
fclose($pipes[2]);
$code = proc_close($proc);
assert_eq($code, 0, "subprocess exit 0 (stderr: {$stderr})");
$decoded = json_decode($stdout, true, 512, JSON_THROW_ON_ERROR);
assert_eq($decoded['request_id'], $validId, 'subprocess request_id');
assert_eq($decoded['result']['id'], 'cli-php', 'subprocess id');
++$passed;

echo "OK ({$passed} test groups passed)\n";
