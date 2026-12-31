"""Unit and CLI tests for sdk/runtime-v1/python/lekalo_runtime_v1.py."""

from __future__ import annotations

import io
import json
import os
import subprocess
import sys
import unittest

sys.path.insert(0, os.path.dirname(__file__))

from lekalo_runtime_v1 import (  # noqa: E402
    MAX_REQUEST_BYTES,
    PROTOCOL,
    RULES_API,
    Runtime,
    RuntimeProtocolError,
    complete_result,
    is_valid_request_id,
    is_valid_token,
    matches_python_interpreter,
    partial_result,
    serve_runtime,
    supports_target_version,
)

VALID_ID = "sha256:" + "b" * 64


def make_req(operation: str, payload: dict | None = None, **overrides: object) -> dict:
    req = {
        "protocol": PROTOCOL,
        "request_id": VALID_ID,
        "operation": operation,
        "input": {} if payload is None else payload,
    }
    req.update(overrides)
    return req


class RuntimeV1PythonTest(unittest.TestCase):
    def test_runtime_versions_follow_the_shared_semver_cases(self) -> None:
        with open(os.path.join(os.path.dirname(__file__), "..", "semver-cases.json"), encoding="utf-8") as f:
            cases = json.load(f)
        for version in cases["valid"]:
            with self.subTest(version=version):
                runtime = Runtime(id="demo", version=version, check=lambda _: complete_result({}))
                self.assertEqual(runtime.describe()["version"], version)
        for version in cases["invalid"]:
            with self.subTest(version=version), self.assertRaises(RuntimeProtocolError) as err:
                Runtime(id="demo", version=version, check=lambda _: complete_result({}))
            self.assertEqual(err.exception.code, "config-version")

    def test_describe_default_and_opt_in_binding_apis(self) -> None:
        rt = Runtime(
            id="example-py",
            version="0.2.0",
            capabilities=["http.routes/v1"],
            check=lambda _inp: complete_result({}),
        )
        reply = rt.handle_request(make_req("describe"))
        self.assertEqual(reply["protocol"], PROTOCOL)
        self.assertEqual(reply["request_id"], VALID_ID)
        self.assertEqual(
            sorted(reply["result"].keys()),
            ["capabilities", "id", "operations", "rules_api", "version"],
        )
        self.assertEqual(
            reply["result"],
            {
                "id": "example-py",
                "version": "0.2.0",
                "rules_api": [RULES_API],
                "capabilities": ["http.routes/v1"],
                "operations": ["check"],
            },
        )

        empty_binding = Runtime(
            id="example-py",
            version="0.2.0",
            binding_apis=[],
            check=lambda _inp: complete_result({}),
        )
        self.assertNotIn("binding_apis", empty_binding.describe())

        with_binding = Runtime(
            id="example-py",
            version="0.2.0",
            binding_apis=["python.decorated-object/v1"],
            check=lambda _inp: complete_result({}),
        )
        self.assertEqual(with_binding.describe()["binding_apis"], ["python.decorated-object/v1"])

    def test_service_only_defaults_and_custom_operations(self) -> None:
        svc = Runtime(
            id="py-sql",
            version="1.0.0",
            capabilities=["sql/v1/postgres/storage.compare-types"],
            operations={"sql.dispatch": lambda inp: {"value": {"dialect": inp["dialect"]}}},
        )
        self.assertEqual(svc.describe()["rules_api"], [])
        self.assertEqual(svc.describe()["operations"], ["sql.dispatch"])
        reply = svc.handle_request(
            make_req("sql.dispatch", {"dialect": "postgres", "operation": "storage.compare-types", "input": {}})
        )
        self.assertEqual(reply["result"], {"value": {"dialect": "postgres"}})

    def test_target_version_semver_and_interpreter_helpers(self) -> None:
        self.assertTrue(supports_target_version(["3.11", "3.12"], "3.12"))
        self.assertFalse(supports_target_version(["3.11", "3.12"], "3.12.1"))
        self.assertTrue(supports_target_version({"min": "3.10", "max": "3.13"}, "3.13.5"))
        self.assertFalse(supports_target_version({"min": "3.10", "max": "3.13"}, "3.14.0"))
        self.assertFalse(supports_target_version({"min": "3.10", "max": "3.13"}, "3"))
        self.assertTrue(matches_python_interpreter("3.12", (3, 12, 4)))
        self.assertTrue(matches_python_interpreter("3.12.4", (3, 12, 4)))
        self.assertFalse(matches_python_interpreter("3.11", (3, 12, 4)))

        rt = Runtime(
            id="py-rt",
            version="0.2.0",
            target_versions={"min": "3.10", "max": "3.13"},
            check=lambda _inp: complete_result({}),
        )
        self.assertEqual(rt.describe()["operations"], ["check", "target.version"])
        self.assertEqual(
            rt.handle_request(make_req("target.version", {"version": "3.12.2"}))["result"],
            {"version": "3.12.2", "supported": True},
        )
        self.assertEqual(
            rt.handle_request(make_req("target.version", {"version": "3.9"}))["result"],
            {"version": "3.9", "supported": False},
        )

        cb_rt = Runtime(
            id="py-rt",
            version="0.2.0",
            target_version=lambda v: matches_python_interpreter(v, (3, 13, 5)),
            check=lambda _inp: complete_result({}),
        )
        self.assertEqual(
            cb_rt.handle_request(make_req("target.version", {"version": "3.13"}))["result"],
            {"version": "3.13", "supported": True},
        )

    def test_check_partial_error_boundary(self) -> None:
        def check_fn(inp: dict) -> dict:
            if any("BAD" in f["content"] for f in inp["files"]):
                raise SyntaxError("broken")
            if inp.get("component") == "malformed":
                return {"unexpected": True}
            facts = {
                pack["id"]: {c["id"]: {"declarations": []} for c in pack["rules"]["checks"]}
                for pack in inp["rules"]
            }
            return complete_result(facts)

        rt = Runtime(id="py-rt", version="0.1.0", check=check_fn)
        ok = rt.handle_request(
            make_req(
                "check",
                {
                    "component": "svc",
                    "files": [{"path": "app.py", "digest": VALID_ID, "content": "def ok(): pass"}],
                    "rules": [
                        {
                            "id": "pack-1",
                            "version": "1.0.0",
                            "digest": VALID_ID,
                            "rules": {
                                "schema": RULES_API,
                                "requires": [],
                                "checks": [{"id": "c1", "schema": {}}],
                            },
                        }
                    ],
                },
            )
        )
        self.assertEqual(
            ok["result"],
            {"state": "complete", "facts": {"pack-1": {"c1": {"declarations": []}}}},
        )

        failed = rt.handle_request(
            make_req(
                "check",
                {
                    "component": "svc",
                    "files": [{"path": "bad.py", "digest": VALID_ID, "content": "BAD"}],
                    "rules": [],
                },
            )
        )
        self.assertEqual(failed["result"], partial_result())
        self.assertEqual(rt.handle_request(make_req("check", {}))["result"], partial_result())
        self.assertEqual(
            rt.handle_request(
                make_req("check", {"component": "malformed", "files": [], "rules": []})
            )["result"],
            partial_result(),
        )

    def test_envelope_validation_and_8mib_limit(self) -> None:
        rt = Runtime(id="py-rt", version="0.1.0", check=lambda _inp: complete_result({}))
        self.assertTrue(is_valid_request_id(VALID_ID))
        self.assertFalse(is_valid_request_id("sha256:short"))
        self.assertTrue(is_valid_token("source.declarations/v1"))
        self.assertFalse(is_valid_token("bad space"))

        with self.assertRaises(RuntimeProtocolError) as ctx:
            rt.handle_request(make_req("describe", protocol="lekalo/runtime/v2"))
        self.assertEqual(ctx.exception.code, "protocol-unsupported")

        with self.assertRaises(RuntimeProtocolError) as ctx:
            rt.handle_request(make_req("describe", request_id="not-sha256"))
        self.assertEqual(ctx.exception.code, "request-id-invalid")

        with self.assertRaises(RuntimeProtocolError) as ctx:
            rt.handle_request({**make_req("describe"), "extra": 1})
        self.assertEqual(ctx.exception.code, "request-invalid")

        with self.assertRaises(RuntimeProtocolError) as ctx:
            rt.handle_bytes(b" " * (MAX_REQUEST_BYTES + 1))
        self.assertEqual(ctx.exception.code, "request-limit")

        out = io.BytesIO()
        with self.assertRaises(RuntimeProtocolError) as ctx:
            serve_runtime(
                id="py-rt",
                version="0.1.0",
                check=lambda _inp: complete_result({}),
                stdin=io.BytesIO(b" " * (MAX_REQUEST_BYTES + 1)),
                stdout=out,
            )
        self.assertEqual(ctx.exception.code, "request-limit")
        self.assertEqual(out.getvalue(), b"")

    def test_serve_runtime_subprocess_stdio(self) -> None:
        sdk_dir = os.path.dirname(os.path.abspath(__file__))
        code = (
            f"import sys; sys.path.insert(0, {sdk_dir!r}); "
            "from lekalo_runtime_v1 import serve_runtime, complete_result, RuntimeProtocolError\n"
            "try:\n"
            "  serve_runtime(id='cli-py', version='0.1.0', target_versions=['3.12'], check=lambda i: complete_result({}))\n"
            "except RuntimeProtocolError as exc:\n"
            "  sys.stderr.write(exc.code); sys.exit(1)\n"
        )
        proc = subprocess.run(
            [sys.executable, "-B", "-c", code],
            input=json.dumps(make_req("describe")).encode("utf-8"),
            capture_output=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, proc.stderr.decode("utf-8", "replace"))
        reply = json.loads(proc.stdout.decode("utf-8"))
        self.assertEqual(reply["protocol"], PROTOCOL)
        self.assertEqual(reply["request_id"], VALID_ID)
        self.assertEqual(reply["result"]["operations"], ["check", "target.version"])

        bad = subprocess.run(
            [sys.executable, "-B", "-c", code],
            input=json.dumps(make_req("describe", request_id="bad")).encode("utf-8"),
            capture_output=True,
            check=False,
        )
        self.assertEqual(bad.returncode, 1)
        self.assertEqual(bad.stdout, b"")
        self.assertEqual(bad.stderr.decode("utf-8"), "request-id-invalid")


if __name__ == "__main__":
    unittest.main()
