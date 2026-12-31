"""Verify the Files stdio catalog and read-only probes in an empty directory."""
import json
import os
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "target" / "release" / ("joons-files.exe" if os.name == "nt" else "joons-files")
manifest = json.loads((ROOT / "module.json").read_text(encoding="utf-8"))
contract = json.loads((ROOT / "files.contract.json").read_text(encoding="utf-8"))


def verify(directory):
    env = dict(os.environ, JOONS_CONTRACT_PROBE="1")
    with subprocess.Popen([BINARY, *contract["args"]], cwd=directory, env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8") as server:
        def request(number, method, expect_invalid=False, **params):
            message = {"jsonrpc": "2.0", "method": method, "params": params}
            if number is not None:
                message["id"] = number
            print(json.dumps(message), file=server.stdin, flush=True)
            if number is not None:
                reply = json.loads(server.stdout.readline())
                assert reply["id"] == number, reply
                if expect_invalid:
                    assert reply.get("error", {}).get("code") == -32602, reply
                    return
                return reply["result"]

        try:
            request(1, "initialize", protocolVersion="2025-06-18", capabilities={},
                    clientInfo={"name": "files-contracts", "version": "1"})
            request(None, "notifications/initialized")
            tools = request(2, "tools/list")["tools"]
            catalog = {t["name"]: t for t in tools}
            assert len(tools) == len(catalog) == len(contract["contracts"])
            assert set(catalog) == {c["tool"] for c in contract["contracts"]}
            assert set(catalog) == {t["id"] for t in manifest["tools"]}
            for index, case in enumerate(contract["contracts"], 3):
                name = case["tool"]
                tool = catalog[name]
                if case.get("metadata_only"):
                    assert tool["annotations"]["destructiveHint"] is True
                    assert tool["inputSchema"] == case["schema"], name
                    continue
                if name == "files.transfer":
                    assert tool["annotations"]["readOnlyHint"] is False
                    assert tool["annotations"]["destructiveHint"] is False
                else:
                    assert tool["annotations"]["readOnlyHint"] is True
                result = request(index, "tools/call", name=name, arguments=case["arguments"])
                assert not result.get("isError"), name
                for key, rule in case["output_schema"]["properties"].items():
                    assert result["structuredContent"][key] == rule["const"], name
            # A misspelled version must not turn a conditional append into an unconditional append.
            path = Path(directory).resolve() / "sample.txt"
            path.write_bytes(b"before")
            try:
                request(101, "tools/call", expect_invalid=True, name="files.write", arguments={
                    "path": str(path), "mode": "append", "content": "after",
                    "expected_verison": "stale"})
                assert path.read_bytes() == b"before"
                request(102, "tools/call", expect_invalid=True, name="files.find", arguments={
                    "path": directory, "pattern": "sample", "file_type": None})
                request(103, "tools/call", expect_invalid=True, name="files.read", arguments={
                    "path": str(path), "mod": "info"})
            finally:
                path.unlink()
        finally:
            server.stdin.close()
            server.wait(timeout=10)
        assert server.returncode == 0
    assert not list(Path(directory).iterdir())
    print(f"{len(catalog)} Files contracts passed")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        verify(tmp)
