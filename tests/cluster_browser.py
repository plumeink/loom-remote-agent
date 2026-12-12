"""Exercise the WebUI against three independent RA processes behind one origin."""

import os
import subprocess
import threading
from http.server import ThreadingHTTPServer

from acceptance_cluster import Cluster
from acceptance_stream import GatedModel
from harness import ROOT


def main():
    for variable in ("LOOM_TEST_PG", "LOOM_TEST_REDIS_URL"):
        if not os.getenv(variable):
            raise SystemExit(f"Set {variable} to an isolated test service")
    test = Cluster()
    model = ThreadingHTTPServer(("127.0.0.1", 0), GatedModel)
    model.release = threading.Event()
    test.addCleanup(model.server_close)
    test.addCleanup(model.shutdown)
    test.addCleanup(model.release.set)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    try:
        pods = test.launch(f"http://127.0.0.1:{model.server_port}")
        pods[0].api("POST", "agents", {"id": "reader", "name": "Reader"})
        sid = pods[1].api("POST", "sessions", {"agent_id": "reader"})["id"]
        with subprocess.Popen(
            ["node", ROOT / "tests/cluster_browser.cjs", sid, *(p.base for p in pods)],
            stdout=subprocess.PIPE,
            text=True,
        ) as node:
            timer = threading.Timer(90, node.kill)
            timer.start()
            try:
                for line in node.stdout:
                    print(line, end="")
                    if line.strip() == "first chunk received from C":
                        pods[2].stop()
                    elif line.strip() == "resumed from cursor on A":
                        model.release.set()
                test.assertEqual(node.wait(), 0)
            finally:
                timer.cancel()
                if node.poll() is None:
                    node.kill()
    finally:
        test.doCleanups()


if __name__ == "__main__":
    main()
