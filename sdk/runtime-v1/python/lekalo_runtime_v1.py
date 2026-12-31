"""Zero-dependency Python stdlib helper for authoring lekalo/runtime/v1 runtimes and services."""

from __future__ import annotations

import io
import json
import math
import re
import sys
from typing import Any, Callable, Mapping, Sequence

PROTOCOL = "lekalo/runtime/v1"
RULES_API = "lekalo/contract-rules/v1"
MAX_REQUEST_BYTES = 8 * 1024 * 1024
MAX_LIST_ITEMS = 128

_TOKEN_RE = re.compile(r"^[A-Za-z0-9._/@-]{1,128}$")
_REQUEST_ID_RE = re.compile(r"^sha256:[a-f0-9]{64}$")
_SEMVER_RE = re.compile(
    r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-(?P<pre>[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
    r"(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$"
)
_NUMERIC_VERSION_RE = re.compile(r"^(0|[1-9]\d*)(?:\.(0|[1-9]\d*))?(?:\.(0|[1-9]\d*))?$")
_REQUEST_KEYS = frozenset({"protocol", "request_id", "operation", "input"})
_CHECK_RESULT_KEYS = frozenset({"state", "facts"})


class RuntimeProtocolError(ValueError):
    """Typed protocol or configuration failure; callers should exit non-zero without writing stdout."""

    def __init__(self, code: str, message: str | None = None) -> None:
        super().__init__(message or code)
        self.code = code


def is_valid_token(value: Any) -> bool:
    return isinstance(value, str) and bool(_TOKEN_RE.match(value))


def is_valid_request_id(value: Any) -> bool:
    return isinstance(value, str) and bool(_REQUEST_ID_RE.match(value))


def _is_valid_semver(value: Any) -> bool:
    match = _SEMVER_RE.fullmatch(value) if isinstance(value, str) else None
    if not match:
        return False
    pre = match.group("pre")
    return pre is None or all(not re.fullmatch(r"0[0-9]+", part) for part in pre.split("."))


def _parse_numeric_version(value: Any) -> tuple[int, ...] | None:
    if not isinstance(value, str):
        return None
    match = _NUMERIC_VERSION_RE.match(value)
    if not match:
        return None
    return tuple(int(part) for part in match.groups() if part is not None)


def _pad_lower(parts: tuple[int, ...]) -> tuple[int, int, int]:
    return (
        parts[0],
        parts[1] if len(parts) > 1 else 0,
        parts[2] if len(parts) > 2 else 0,
    )


def _pad_upper(parts: tuple[int, ...]) -> tuple[float, float, float]:
    return (
        float(parts[0]),
        float(parts[1]) if len(parts) > 1 else math.inf,
        float(parts[2]) if len(parts) > 2 else math.inf,
    )


def _normalize_target_versions(spec: Any) -> dict[str, Any] | None:
    if spec is None:
        return None
    if isinstance(spec, (list, tuple)):
        if not spec or any(not is_valid_token(item) for item in spec):
            raise RuntimeProtocolError(
                "config-target-versions",
                "target_versions sequence must contain non-empty valid tokens",
            )
        return {
            "versions": frozenset(spec),
            "min": None,
            "max": None,
            "require_minor": False,
        }
    if not isinstance(spec, Mapping):
        raise RuntimeProtocolError(
            "config-target-versions",
            "target_versions must be a sequence or {min, max, versions} mapping",
        )
    unknown = set(spec.keys()) - {"versions", "min", "max"}
    if unknown:
        raise RuntimeProtocolError(
            "config-target-versions",
            f"unknown target_versions key(s): {', '.join(sorted(map(str, unknown)))}",
        )
    versions: frozenset[str] | None = None
    if "versions" in spec and spec["versions"] is not None:
        raw_versions = spec["versions"]
        if (
            not isinstance(raw_versions, (list, tuple))
            or not raw_versions
            or any(not is_valid_token(item) for item in raw_versions)
        ):
            raise RuntimeProtocolError(
                "config-target-versions",
                "target_versions.versions must be a non-empty sequence of valid tokens",
            )
        versions = frozenset(raw_versions)

    min_ver: tuple[int, ...] | None = None
    if "min" in spec and spec["min"] is not None:
        min_ver = _parse_numeric_version(spec["min"])
        if min_ver is None:
            raise RuntimeProtocolError(
                "config-target-versions", f"invalid target_versions.min: {spec['min']!r}"
            )

    max_ver: tuple[int, ...] | None = None
    if "max" in spec and spec["max"] is not None:
        max_ver = _parse_numeric_version(spec["max"])
        if max_ver is None:
            raise RuntimeProtocolError(
                "config-target-versions", f"invalid target_versions.max: {spec['max']!r}"
            )

    if versions is None and min_ver is None and max_ver is None:
        raise RuntimeProtocolError(
            "config-target-versions",
            "target_versions must specify versions, min, or max",
        )
    if min_ver is not None and max_ver is not None:
        if tuple(float(x) for x in _pad_lower(min_ver)) > _pad_upper(max_ver):
            raise RuntimeProtocolError(
                "config-target-versions",
                "target_versions.min exceeds target_versions.max",
            )

    require_minor = (min_ver is not None and len(min_ver) >= 2) or (
        max_ver is not None and len(max_ver) >= 2
    )
    return {
        "versions": versions,
        "min": min_ver,
        "max": max_ver,
        "require_minor": require_minor,
    }


def _match_target_version(matcher: dict[str, Any], version: Any) -> bool:
    if not is_valid_token(version):
        return False
    if matcher["versions"] is not None and version in matcher["versions"]:
        return True
    if matcher["min"] is not None or matcher["max"] is not None:
        parsed = _parse_numeric_version(version)
        if parsed is None:
            return False
        if matcher["require_minor"] and len(parsed) < 2:
            return False
        padded = _pad_lower(parsed)
        if matcher["min"] is not None and padded < _pad_lower(matcher["min"]):
            return False
        if matcher["max"] is not None and tuple(float(x) for x in padded) > _pad_upper(matcher["max"]):
            return False
        return True
    return False


def supports_target_version(spec: Any, version: str) -> bool:
    """Return True if version matches an exact token list or semver {min, max, versions} spec."""
    matcher = _normalize_target_versions(spec)
    return matcher is not None and _match_target_version(matcher, version)


def matches_python_interpreter(
    version: str, version_info: Sequence[int] | None = None
) -> bool:
    """Return True if version matches the running Python interpreter major.minor or major.minor.micro."""
    info = sys.version_info if version_info is None else version_info
    accepted = {
        f"{info[0]}.{info[1]}",
        f"{info[0]}.{info[1]}.{info[2]}",
    }
    return isinstance(version, str) and version in accepted


def complete_result(facts: Mapping[str, Mapping[str, Any]] | None = None) -> dict[str, Any]:
    if facts is None:
        return {"state": "complete", "facts": {}}
    if not isinstance(facts, Mapping):
        raise RuntimeProtocolError("check-result-invalid", "facts must be a mapping")
    return {"state": "complete", "facts": dict(facts)}


def partial_result() -> dict[str, Any]:
    return {"state": "partial", "facts": {}}


def _normalize_token_list(values: Any, field_name: str) -> list[str]:
    if not isinstance(values, (list, tuple)):
        raise RuntimeProtocolError(f"config-{field_name}", f"{field_name} must be a sequence")
    if len(values) > MAX_LIST_ITEMS:
        raise RuntimeProtocolError(
            f"config-{field_name}", f"{field_name} exceeds {MAX_LIST_ITEMS} items"
        )
    seen: set[str] = set()
    out: list[str] = []
    for item in values:
        if not is_valid_token(item):
            raise RuntimeProtocolError(
                f"config-{field_name}", f"invalid token in {field_name}: {item!r}"
            )
        if item in seen:
            raise RuntimeProtocolError(
                f"config-{field_name}", f"duplicate token in {field_name}: {item!r}"
            )
        seen.add(item)
        out.append(item)
    return out


def _validate_check_result(value: Any) -> dict[str, Any] | None:
    if not isinstance(value, dict) or set(value.keys()) != _CHECK_RESULT_KEYS:
        return None
    state = value["state"]
    facts = value["facts"]
    if state not in ("complete", "partial") or not isinstance(facts, dict):
        return None
    if state == "complete":
        for pkg_facts in facts.values():
            if not isinstance(pkg_facts, dict):
                return None
    return {"state": state, "facts": facts}


def _reject_json_constant(token: str) -> Any:
    raise ValueError(f"non-standard JSON constant: {token}")


class Runtime:
    """Strict lekalo/runtime/v1 request dispatcher."""

    def __init__(
        self,
        *,
        id: str,
        version: str,
        capabilities: Sequence[str] = (),
        rules_api: Sequence[str] | None = None,
        binding_apis: Sequence[str] | None = None,
        target_versions: Any = None,
        target_version: Callable[[str], bool] | None = None,
        check: Callable[[dict[str, Any]], dict[str, Any]] | None = None,
        operations: Mapping[str, Callable[[dict[str, Any]], dict[str, Any]]] | None = None,
    ) -> None:
        if not is_valid_token(id):
            raise RuntimeProtocolError("config-id", "id must be a valid runtime token")
        if not _is_valid_semver(version):
            raise RuntimeProtocolError("config-version", "version must be a valid semver string")
        if check is not None and not callable(check):
            raise RuntimeProtocolError("config-check", "check must be callable")
        if target_version is not None and not callable(target_version):
            raise RuntimeProtocolError("config-target-version", "target_version must be callable")
        if target_versions is not None and target_version is not None:
            raise RuntimeProtocolError(
                "config-target-version",
                "specify either target_versions or target_version, not both",
            )
        if operations is not None and not isinstance(operations, Mapping):
            raise RuntimeProtocolError("config-operations", "operations must be a mapping")

        self._id = id
        self._version = version
        self._capabilities = _normalize_token_list(list(capabilities), "capabilities")
        default_rules_api = [RULES_API] if check is not None else []
        self._rules_api = _normalize_token_list(
            default_rules_api if rules_api is None else list(rules_api),
            "rules_api",
        )
        self._binding_apis = (
            _normalize_token_list(list(binding_apis), "binding_apis")
            if binding_apis is not None
            else []
        )
        self._target_matcher = _normalize_target_versions(target_versions)
        self._target_version_fn = target_version
        self._check_fn = check

        advertised: list[str] = []
        op_handlers: dict[str, Callable[[dict[str, Any]], dict[str, Any]]] = {}

        if check is not None:
            advertised.append("check")
        if self._target_matcher is not None or self._target_version_fn is not None:
            advertised.append("target.version")

        for op_name, handler in (operations or {}).items():
            if not is_valid_token(op_name) or op_name == "describe":
                raise RuntimeProtocolError(
                    "config-operations", f"invalid or reserved operation name: {op_name!r}"
                )
            if not callable(handler):
                raise RuntimeProtocolError(
                    "config-operations", f"operation handler must be callable: {op_name!r}"
                )
            if op_name in advertised:
                raise RuntimeProtocolError(
                    "config-operations", f"duplicate operation registration: {op_name!r}"
                )
            advertised.append(op_name)
            op_handlers[op_name] = handler

        if len(advertised) > MAX_LIST_ITEMS:
            raise RuntimeProtocolError(
                "config-operations", f"operations exceed {MAX_LIST_ITEMS} items"
            )

        self._operations = advertised
        self._op_handlers = op_handlers

    def describe(self) -> dict[str, Any]:
        desc: dict[str, Any] = {
            "id": self._id,
            "version": self._version,
            "rules_api": list(self._rules_api),
            "capabilities": list(self._capabilities),
            "operations": list(self._operations),
        }
        if self._binding_apis:
            desc["binding_apis"] = list(self._binding_apis)
        return desc

    def handle_request(self, request: Any) -> dict[str, Any]:
        if not isinstance(request, dict) or set(request.keys()) != _REQUEST_KEYS:
            raise RuntimeProtocolError(
                "request-invalid",
                "request must be a JSON object with exact keys protocol, request_id, operation, input",
            )
        if request["protocol"] != PROTOCOL:
            raise RuntimeProtocolError(
                "protocol-unsupported", f"unsupported protocol: {request['protocol']!r}"
            )
        request_id = request["request_id"]
        if not is_valid_request_id(request_id):
            raise RuntimeProtocolError(
                "request-id-invalid", "request_id must match sha256:<64 lowercase hex>"
            )
        operation = request["operation"]
        if not is_valid_token(operation):
            raise RuntimeProtocolError("operation-invalid", "operation must be a valid token")
        payload = request["input"]
        if not isinstance(payload, dict):
            raise RuntimeProtocolError("input-invalid", "input must be a JSON object")

        if operation == "describe":
            result = self.describe()
        elif operation == "target.version" and (
            self._target_matcher is not None or self._target_version_fn is not None
        ):
            requested_version = payload.get("version")
            if not is_valid_token(requested_version):
                raise RuntimeProtocolError(
                    "target-version-invalid",
                    "target.version input must include a valid version string",
                )
            if self._target_version_fn is not None:
                supported = self._target_version_fn(requested_version)
            else:
                supported = _match_target_version(self._target_matcher, requested_version)
            if not isinstance(supported, bool):
                raise RuntimeProtocolError(
                    "target-version-invalid",
                    "target_version callback must return a bool",
                )
            result = {"version": requested_version, "supported": supported}
        elif operation == "check" and self._check_fn is not None:
            try:
                files = payload.get("files")
                rules = payload.get("rules")
                component = payload.get("component")
                target_ver = payload.get("target_version")
                if (
                    not isinstance(files, list)
                    or not isinstance(rules, list)
                    or (component is not None and not isinstance(component, str))
                    or (target_ver is not None and not isinstance(target_ver, str))
                ):
                    result = partial_result()
                else:
                    checked = self._check_fn(payload)
                    validated = _validate_check_result(checked)
                    result = validated if validated is not None else partial_result()
            except Exception:
                result = partial_result()
        elif operation in self._op_handlers:
            result = self._op_handlers[operation](payload)
            if not isinstance(result, dict):
                raise RuntimeProtocolError(
                    "result-invalid", f"operation {operation!r} must return a JSON object"
                )
        else:
            raise RuntimeProtocolError(
                "operation-unsupported", f"unsupported operation: {operation!r}"
            )

        return {
            "protocol": PROTOCOL,
            "request_id": request_id,
            "result": result,
        }

    def handle_bytes(self, raw: bytes | bytearray | str) -> dict[str, Any]:
        if isinstance(raw, str):
            raw_bytes = raw.encode("utf-8")
        elif isinstance(raw, (bytes, bytearray)):
            raw_bytes = bytes(raw)
        else:
            raise RuntimeProtocolError("request-invalid", "raw input must be bytes or str")

        if len(raw_bytes) > MAX_REQUEST_BYTES:
            raise RuntimeProtocolError(
                "request-limit", f"request exceeds {MAX_REQUEST_BYTES} bytes"
            )
        try:
            text = raw_bytes.decode("utf-8")
        except UnicodeDecodeError as exc:
            raise RuntimeProtocolError("request-encoding", "request is not valid UTF-8") from exc
        try:
            parsed = json.loads(text, parse_constant=_reject_json_constant)
        except ValueError as exc:
            raise RuntimeProtocolError("request-json", "request is not valid JSON") from exc
        return self.handle_request(parsed)


def _read_bounded_bytes(stream: Any, limit: int) -> bytes:
    reader = getattr(stream, "buffer", stream)
    chunks: list[bytes] = []
    total = 0
    chunk_size = 65536
    while True:
        chunk = reader.read(min(chunk_size, limit + 1 - total))
        if not chunk:
            break
        raw = chunk.encode("utf-8") if isinstance(chunk, str) else bytes(chunk)
        total += len(raw)
        if total > limit:
            raise RuntimeProtocolError("request-limit", f"request exceeds {limit} bytes")
        chunks.append(raw)
    return b"".join(chunks)


def serve_runtime(
    *,
    id: str,
    version: str,
    capabilities: Sequence[str] = (),
    rules_api: Sequence[str] | None = None,
    binding_apis: Sequence[str] | None = None,
    target_versions: Any = None,
    target_version: Callable[[str], bool] | None = None,
    check: Callable[[dict[str, Any]], dict[str, Any]] | None = None,
    operations: Mapping[str, Callable[[dict[str, Any]], dict[str, Any]]] | None = None,
    stdin: Any = None,
    stdout: Any = None,
) -> dict[str, Any]:
    """Read one bounded lekalo/runtime/v1 request from stdin and write one JSON response to stdout."""
    runtime = Runtime(
        id=id,
        version=version,
        capabilities=capabilities,
        rules_api=rules_api,
        binding_apis=binding_apis,
        target_versions=target_versions,
        target_version=target_version,
        check=check,
        operations=operations,
    )
    in_stream = sys.stdin if stdin is None else stdin
    out_stream = sys.stdout if stdout is None else stdout
    raw_bytes = _read_bounded_bytes(in_stream, MAX_REQUEST_BYTES)
    response = runtime.handle_bytes(raw_bytes)
    encoded = json.dumps(response, allow_nan=False, separators=(",", ":"))
    encoded_bytes = encoded.encode("utf-8")
    if len(encoded_bytes) > MAX_REQUEST_BYTES:
        raise RuntimeProtocolError(
            "response-limit", f"response exceeds {MAX_REQUEST_BYTES} bytes"
        )
    if isinstance(out_stream, io.BufferedIOBase) or isinstance(out_stream, io.RawIOBase):
        out_stream.write(encoded_bytes)
    else:
        out_stream.write(encoded)
    return response
