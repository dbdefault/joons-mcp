"""Offline MCP checks with a private working directory and synthetic environment."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
EXE = "joons-exec.exe" if os.name == "nt" else "joons-exec"
BIN = Path(os.getenv("EXEC_TEST_BINARY", ROOT / "target" / "release" / EXE)).resolve()


def rpc(proc, method, params, ident=None):
    msg = dict(jsonrpc="2.0", method=method, params=params)
    if ident is not None:
        msg["id"] = ident
    print(json.dumps(msg), file=proc.stdin, flush=True)
    if ident is not None:
        while line := proc.stdout.readline():
            response = json.loads(line)
            if response.get("id") == ident:
                return response
        raise RuntimeError(f"Unexpected EOF for {method}")


def test_server():
    with tempfile.TemporaryDirectory() as tmp:
        env = dict(PATH=tmp, HOME=tmp, JOONS_CONTRACT_PROBE="1")
        if os.name == "nt":
            env["SystemRoot"] = os.environ["SystemRoot"]
        with subprocess.Popen([BIN, "serve"], env=env, cwd=tmp, text=True,
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
            rpc(proc, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": {"name": "fixture", "version": "1"}}, 1)
            rpc(proc, "notifications/initialized", {})
            tools = rpc(proc, "tools/list", {}, 2)["result"]["tools"]
            catalog = {t["name"]: t for t in tools}
            assert set(catalog) == {"exec.env", "exec.which", "exec.run", "exec.start", "exec.status", "exec.stop"}
            assert catalog["exec.which"]["inputSchema"]["required"] == ["name"]
            assert catalog["exec.start"]["inputSchema"]["required"] == ["command"]
            assert catalog["exec.status"]["inputSchema"]["required"] == []
            assert catalog["exec.stop"]["inputSchema"]["required"] == ["job_id"]
            for tool, args in (("exec.env", {"name": None}), ("exec.env", {"name": False}),
                               ("exec.env", {"nam": "typo"}), ("exec.which", {}),
                               ("exec.which", {"name": "   "}),
                               ("exec.run", {"command": "", "cwd": 23}),
                               ("exec.run", {"command": "", "shell": None}),
                               ("exec.start", {"command": "   "}),
                               ("exec.status", {"tail_bytes": "bad"}),
                               ("exec.stop", {"job_id": "   "})):
                result = rpc(proc, "tools/call", {"name": tool, "arguments": args}, 3)
                assert result["error"]["code"] == -32602
            blank = rpc(proc, "tools/call", {"name": "exec.which",
                        "arguments": {"name": "   "}}, 3)
            assert blank["error"]["code"] == -32602
            assert blank["error"]["data"]["error_code"] == "INVALID_ARGUMENTS"
            assert blank["error"]["data"]["field"] == "name"
            result = rpc(proc, "tools/call", {"name": "exec.which",
                         "arguments": {"name": "fixture"}}, 4)
            assert result["result"]["structuredContent"]["probe"] is True
            status_probe = rpc(proc, "tools/call", {"name": "exec.status",
                               "arguments": {}}, 5)
            assert status_probe["result"]["structuredContent"]["probe"] is True
            assert status_probe["result"]["structuredContent"]["tool"] == "exec.status"
            schema = catalog["exec.run"]["inputSchema"]
            assert schema["required"] == ["command"]
            assert schema["properties"]["command"]["description"].startswith("Required.")
            for optional in ("cwd", "timeout_ms", "shell"):
                assert schema["properties"][optional]["description"].startswith("Optional.")
            desc = catalog["exec.run"]["description"]
            assert "200,000" in desc and "timed_out" in desc and "truncated" in desc
            assert "encoding_lossy" in desc
            assert "Required argument: command." in desc
            assert "Optional arguments: cwd, timeout_ms and shell." in desc
            proc.stdin.close()
            assert proc.wait(timeout=10) == 0
        assert not list(Path(tmp).iterdir())
    print("Exec: 6 tools, 10 invalid inputs, isolated lookup and output limits")


if __name__ == "__main__":
    test_server()
