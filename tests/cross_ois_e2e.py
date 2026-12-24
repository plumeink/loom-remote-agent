"""Two independent OIS databases, OICs and publication domains. Only the model is synthetic."""

import argparse
import json
import os
import secrets
import shutil
import subprocess
import tempfile
import threading
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from harness import Instance, free_port
from oi_onboarding_e2e import request
from oi_workspace_e2e import eventually, launch, write


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        last = body["messages"][-1]
        msg = {"role": "assistant"}
        if getattr(self.server, "program", False):
            if last["role"] == "user":
                operation = ("search_tools", {"query": "read_pair"})
            elif (
                "code_mode_read_pair" in last["content"]
                and "from-agent" not in last["content"]
            ):
                operation = (
                    "code_exec",
                    {
                        "code": "return tools.call('code_mode_read_pair',{msg='from-agent'})"
                    },
                )
            else:
                operation = None
            if operation:
                msg["tool_calls"] = [
                    {
                        "id": secrets.token_hex(5),
                        "type": "function",
                        "function": {
                            "name": operation[0],
                            "arguments": json.dumps(operation[1]),
                        },
                    }
                ]
                finish = "tool_calls"
            else:
                msg["content"] = "done"
                finish = "stop"
        elif last["role"] == "user":
            code = """local info=tools.describe('filesystem_read_file')
            assert(type(info)=="table" and info.input_schema)
            assert(#tools.search('filesystem_read_file')==1)
            assert(not info.binding and not info.credential and not info.instance)
            local schema=info.input_schema
            local choices=schema.properties.target.enum
            assert(choices[1]=='executor/onbox')
            if input.expected then
                assert(#choices==2 and choices[2]=='files/files')
            else
                assert(#choices==1)
            end
            local required=false
            for _, key in ipairs(schema.required) do
                if key=='target' then required=true end
            end
            assert(required)
            return tools.parallel({{id='filesystem_read_file',args={target='executor/onbox',path='sample.txt'}},
                                   {id='filesystem_read_file',args={target='files/files',path='sample.txt'}}})"""
            msg["tool_calls"] = [
                {
                    "id": secrets.token_hex(5),
                    "type": "function",
                    "function": {
                        "name": "code_exec",
                        "arguments": json.dumps(
                            {"code": code, "input": {"expected": self.server.allow}}
                        ),
                    },
                }
            ]
            finish = "tool_calls"
        else:
            msg["content"] = "done"
            finish = "stop"
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(
            json.dumps(
                {"choices": [{"message": msg, "finish_reason": finish}]}
            ).encode()
        )


def check(args, root, stack):
    model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    stack.callback(model.server_close)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    stack.callback(model.shutdown)
    test_env = {
        "TEST_DB": os.environ["LOOM_TEST_POSTGRES_URL"],
        "TEST_REDIS": os.environ["LOOM_TEST_REDIS_URL"],
    }
    bindings = {}
    marker = secrets.token_hex(20)
    home = root / "files"
    home.mkdir()
    (home / "sample.txt").write_text(marker)
    local = root / "nearby"
    local.mkdir()
    local_marker = secrets.token_hex(20)
    (local / "sample.txt").write_text(local_marker)
    suffix = ".exe" if os.name == "nt" else ""
    second_marker = secrets.token_hex(20)
    (local / "second.txt").write_text(second_marker)
    dependency = {
        "service": "onbox",
        "action": "read_file",
        "expected_source": {
            "channel": "executor",
            "app": "filesystem",
            "action": "read_file",
        },
    }
    for name, app, action, manifest in [
        ("files", "filesystem", "read_file", args.filesystem),
        ("executor", "code-mode", "execute", args.code_mode),
    ]:
        d = root / name
        url = f"http://127.0.0.1:{free_port()}"
        realm = name + "-" + secrets.token_hex(8)
        keys = {
            k: "TEST_" + name.upper() + "_" + k
            for k in ("KEY", "CONSUMER", "ADMIN", "DEVICE")
        }
        for k in keys.values():
            test_env[k] = secrets.token_hex(32)
        env = {**os.environ, **test_env}
        source = {"channel": name, "app": app, "action": action}
        channel = {"expected_host_id": name, "credential_env": keys["DEVICE"]}
        if name == "executor":
            channel["delegate_actions"] = ["code-mode.execute"]
            channel.update(
                publish_services=["programs"],
                publish_credential_env=keys["CONSUMER"],
                app_consumers={
                    "code-mode": {
                        "credential_env": keys["CONSUMER"],
                        "services": ["onbox"],
                    }
                },
            )
        services = {
            name: {
                "actions": [{"name": action, "source": source}],
                "access": {"credential_env": keys["CONSUMER"]},
            }
        }
        if name == "executor":
            services["onbox"] = {
                "actions": [
                    {
                        "name": "read_file",
                        "source": {
                            "channel": name,
                            "app": "filesystem",
                            "action": "read_file",
                        },
                    }
                ],
                "access": {"credential_env": keys["CONSUMER"]},
            }
        write(
            d / "ois.yaml",
            {
                "version": 1,
                "server": {"listen": url.split("//")[1], "public_url": url},
                "admin": {"token_env": keys["ADMIN"]},
                "channels": {name: channel},
                "core": {
                    "realm": realm,
                    "endpoint": "ois",
                    "database_env": "TEST_DB",
                    "redis_url_env": "TEST_REDIS",
                    "peers": {
                        "ra": {
                            "key_env": keys["KEY"],
                            "consumer_token_env": keys["CONSUMER"],
                        }
                    },
                },
                "services": services,
            },
        )
        launch(stack, args.bin / ("ois" + suffix), d / "ois.yaml", env, d)
        identity = eventually(lambda url=url: request(url + "/.well-known/loom-oi"))[
            "instance_id"
        ]
        cfg = d / "oic.yaml"
        write(
            cfg,
            {
                "version": 1,
                "host": {"id": name},
                "channel": {"id": name},
                "ois": {"url": url, "credential_env": keys["DEVICE"]},
                "app_config": {
                    "filesystem": {
                        "root": str(home if name == "files" else local),
                        "read_only": True,
                    },
                    "code-mode": {
                        "state_dir": str(d / "programs"),
                        "approved_dependencies": {"read_pair": {"read": dependency}},
                    },
                },
            },
        )
        oic = args.bin / ("oic" + suffix)
        launch(stack, oic, cfg, env, d)
        ctl = [str(oic), "--config", str(cfg)]
        eventually(
            lambda ctl=ctl, env=env: (
                subprocess.run(
                    ctl + ["status"],
                    env=env,
                    capture_output=True,
                    timeout=5,
                    check=False,
                ).returncode
                == 0
            )
        )
        if name == "executor":
            # Only the authoring deployment publishes these management actions.
            pkg = d / "package"
            pkg.mkdir()
            manifest = manifest.resolve()
            shutil.copy2(manifest.parent / ("loom-code-mode" + suffix), pkg)
            (pkg / "app.yaml").write_text(
                manifest.read_text(encoding="utf8")
                + "\nservice: {name: programs, actions: [save_program,test_program,publish_program,unpublish_program]}\n",
                encoding="utf8",
            )
            for command in (["install", str(pkg / "app.yaml")], ["run", "code-mode"]):
                subprocess.run(
                    ctl + command,
                    env=env,
                    stdout=subprocess.PIPE,
                    check=True,
                    timeout=35,
                )
        else:
            subprocess.run(
                ctl + ["load", str(manifest.resolve())],
                env=env,
                stdout=subprocess.PIPE,
                check=True,
                timeout=35,
            )
        peer = {
            "realm": realm,
            "endpoint": "ois",
            "peer": "ra",
            "origin": url,
            "redis_url_env": "TEST_REDIS",
            "key_env": keys["KEY"],
            "consumer_token_env": keys["CONSUMER"],
        }
        bindings[identity] = peer
        if name == "files":
            files_id = identity
            peer["approval_services"] = ["files"]
            test_env.update(
                LOOM_OI_LOCAL_URL=url,
                LOOM_OI_LOCAL_INSTANCE_ID=identity,
                LOOM_OI_LOCAL_OWNER="qa",
                LOOM_OI_LOCAL_WORKSPACE_TOKEN=env[keys["CONSUMER"]],
            )
        else:
            assert files_id != identity
            subprocess.run(
                ctl + ["load", str(args.filesystem.resolve())],
                env=env,
                stdout=subprocess.PIPE,
                check=True,
                timeout=35,
            )
            peer["executor"] = {
                "service": name,
                "action": action,
                "expected_source": source,
                "local_services": ["onbox"],
            }
            peer["share_with_executor"] = [files_id]
    test_env.update(
        LOOM_OI_PEERS=json.dumps(bindings),
        LOOM_NAMESPACE=realm + "-agent",
        LOOM_DATABASE_URL=test_env["TEST_DB"],
        LOOM_MODEL_ROUTES=json.dumps(
            {
                "test": {
                    "model": "fixture",
                    "base_url": f"http://127.0.0.1:{model.server_port}",
                }
            }
        ),
    )
    ra = stack.enter_context(Instance(test_env))

    def admin(method, path, data=None):
        return ra.api(method, path, data, token="admin-token")

    svc = eventually(
        lambda: next(
            (
                s
                for s in admin("GET", "catalog/toolsets")
                if s.get("service") == "files" and s.get("ready")
            ),
            None,
        )
    )
    admin("POST", "oi/connect", {"url": url})
    nearby = eventually(
        lambda: next(
            (
                s
                for s in admin("GET", "catalog/toolsets")
                if s.get("service") == "onbox" and s.get("ready")
            ),
            None,
        )
    )
    verify_published_program(
        ra, model, url, env[keys["CONSUMER"]], dependency, local_marker, second_marker
    )
    tool = svc["id"] + ".read_file"
    onbox = nearby["id"] + ".read_file"
    admin(
        "POST",
        "agents",
        {
            "id": "reader",
            "tools": [{"tool": tool}, {"tool": onbox}],
            "grants": {"tools": [tool, onbox]},
            "default_services": [],
        },
    )
    sid = ra.api(
        "POST",
        "sessions",
        {"agent_id": "reader", "services": [svc["id"], nearby["id"]]},
    )["id"]
    for approved in (True, False):
        if not approved:
            ra.stop()
            peer["share_with_executor"] = []
            ra.env["LOOM_OI_PEERS"] = json.dumps(bindings)
            ra.start()
        model.allow = approved
        rid = ra.send(sid, "read sample.txt")["run_id"]
        if approved:
            held = ra.wait(rid, ("waiting", "failed", "completed"), timeout=25)
            before = ra.api("GET", f"runs/{rid}/tool-calls")
            assert held["status"] == "waiting", [
                (c["tool_id"], c.get("error")) for c in before
            ]
            item = next(c for c in before if c["tool_id"] == tool)
            assert item["status"] == "awaiting_approval"
            for _ in range(2):
                ra.api(
                    "POST",
                    "tool-calls/" + item["id"] + "/approval",
                    {"allow": True, "arguments": item["arguments"]},
                    token="approve-token",
                    key="once",
                )
        run = ra.wait(rid, timeout=40)
        calls = ra.api("GET", f"runs/{rid}/tool-calls")
        details = [
            (c["tool_id"], c["status"], str(c.get("error"))[:295]) for c in calls
        ]
        assert run["status"] == "completed", (run.get("error"), details)
        parent = next(c for c in calls if c["tool_id"] == "code_exec")
        reads = [c for c in calls if c["tool_id"] == tool]
        assert parent["external_dispatch"]["transport"] == "core"
        native = [c for c in calls if c["tool_id"] == onbox]
        assert len(native) == 1 and native[0]["external_dispatch"].get("delegated"), (
            details
        )
        assert (
            native[0]["parent_id"] == parent["id"]
            and native[0]["status"] == "completed"
            and native[0]["target"] == "executor/onbox"
            and native[0]["arguments"] == {"path": "sample.txt"}
        ), details
        assert local_marker in str(parent["result"]), details
        if approved:
            assert len(reads) == 1 and reads[0]["parent_id"] == parent["id"], details
            assert reads[0]["external_dispatch"]["transport"] == "core"
            assert not reads[0]["external_dispatch"].get("delegated")
            assert reads[0]["target"] == "files/files"
            assert reads[0]["arguments"] == {"path": "sample.txt"}
            assert marker in str(parent.get("result")), details
        else:
            assert (
                not reads
                and marker not in str(parent.get("result"))
                and "INVALID_TARGET" in parent["result"][1]["error"]
            ), details
        print("delegation", "allowed" if approved else "denied", rid, details)


def verify_published_program(ra, model, url, token, dependency, first, second):
    def author(action, arguments):
        return request(
            url + "/api/v1/exec",
            {
                "service": "programs",
                "action": action,
                "expected_source": {
                    "channel": "executor",
                    "app": "code-mode",
                    "action": action,
                },
                "arguments": arguments,
            },
            token,
        )["result"]

    def directory():
        return next(
            (
                s
                for s in ra.api("GET", "catalog/toolsets", token="admin-token")
                if s.get("service") == "programs" and s.get("ready")
            ),
            None,
        )

    service = eventually(directory)
    draft = {
        "id": "read_pair",
        "description": "Read two local files",
        "code": """local pair=tools.parallel({{id='read',args={path='sample.txt'}},
          {id='read',args={path='second.txt'}}}); return {first=pair[1],second=pair[2],msg=input.msg}""",
        "schema": {
            "input": {"type": "object", "properties": {"msg": {"type": "string"}}},
            "output": {"type": "object"},
        },
        "dependencies": {"read": dependency},
    }
    revision = author("save_program", draft)["revision"]
    dry_run = author(
        "test_program",
        {
            "id": "read_pair",
            "revision": revision,
            "input": {"msg": "test"},
            "mocks": {"read": "fixture"},
        },
    )
    assert len(dry_run["children"]) == 2
    assert all(c["status"] == "mocked" for c in dry_run["children"])
    key = service["id"] + ".read_pair"
    assert key not in service["members"]
    registered = author("publish_program", {"id": "read_pair", "revision": revision})
    assert registered["registration"]["published"]

    def sync():
        ra.api(
            "POST",
            "plugins/" + service["id"].rsplit(".", 1)[0] + "/refresh",
            {},
            token="admin-token",
        )
        return key in (directory() or {}).get("members", [])

    eventually(sync)
    ra.api(
        "POST",
        "agents",
        {
            "id": "pair-reader",
            "tools": [{"tool": key}],
            "grants": {"tools": [key]},
            "default_services": [],
        },
        token="admin-token",
    )
    sid = ra.api(
        "POST", "sessions", {"agent_id": "pair-reader", "services": [service["id"]]}
    )["id"]
    model.program = True
    rid = ra.send(sid, "read published pair")["run_id"]
    run = ra.wait(rid, timeout=50)
    calls = ra.api("GET", f"runs/{rid}/tool-calls")
    details = [
        (
            c["tool_id"],
            c["status"],
            str(c.get("error"))[:180],
            str(c.get("result"))[:190],
        )
        for c in calls
    ]
    assert run["status"] == "completed", details
    search = next(c for c in calls if c["tool_id"] == "search_tools")
    assert "code_mode_read_pair" in str(search["result"]) and "save_program" not in str(
        search["result"]
    ), details
    execution = next((c for c in calls if c["tool_id"] == key), None)
    assert execution and execution["status"] == "completed", details
    assert execution["external_dispatch"]["transport"] == "core"
    assert execution["external_dispatch"]["binding"]["action_revision"] == revision
    output = execution["result"]["structuredContent"]
    assert (
        output["msg"] == "from-agent"
        and first in str(output["first"])
        and second in str(output["second"])
    )
    second_revision = author(
        "save_program",
        {
            **draft,
            "expected_revision": revision,
            "code": draft["code"].replace("msg=input.msg", "msg=input.msg,version=2"),
        },
    )["revision"]
    assert second_revision != revision
    assert author("publish_program", {"id": "read_pair", "revision": second_revision})[
        "registration"
    ]["published"]
    eventually(sync)
    rid2 = ra.send(sid, "read updated pair")["run_id"]
    assert ra.wait(rid2, timeout=50)["status"] == "completed"

    def execution_of(run_id):
        return next(
            c for c in ra.api("GET", f"runs/{run_id}/tool-calls") if c["tool_id"] == key
        )

    updated = execution_of(rid2)
    assert updated["external_dispatch"]["binding"]["action_revision"] == second_revision
    assert updated["result"]["structuredContent"]["version"] == 2
    assert (
        execution_of(rid)["external_dispatch"]["binding"]["action_revision"] == revision
    )
    print("Earlier Run retains the first revision, new Run uses revision 2", rid2)
    author("unpublish_program", {"id": "read_pair"})
    eventually(lambda: not sync())
    preview = ra.api(
        "POST",
        "agents/pair-reader/tools/preview",
        {"session_id": sid},
        token="admin-token",
    )
    assert "code_mode_read_pair" not in str(preview)
    model.program = False
    print(
        "RA discovered and invoked published read_pair, verified both files and withdrawal",
        rid,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("bin", "code-mode", "filesystem"):
        parser.add_argument("--" + option, type=Path, required=True)
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as s:
        check(parser.parse_args(), Path(tmp), s)
