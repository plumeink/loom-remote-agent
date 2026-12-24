"""Exercise administrator onboarding against independent HTTP OIS fixtures."""
import json
import threading
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError

from harness import Instance


class Ois(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def reply(self, status, data):
        payload = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def do_GET(self):
        self.server.requests.append((self.path, self.headers.get("Authorization")))
        if self.path == "/.well-known/loom-oi":
            return self.reply(200, {"product": self.server.product, "protocol": "loom-oi-connect.v1",
                                    "instance_id": self.server.identity})
        if self.path == "/api/v1/consumer/instances":
            granted = self.headers.get("Authorization") == "Bearer fixture-device-token"
            instances = [{"id": "files", "host": "mac", "channel":"mac","app":"fs","ready": True, "actions": [{"name": "read", "description": "Read file",
                         "inputSchema": {"type": "object"},
                         "source": {"channel": "mac", "app": "fs", "action": "read"}}]}]
            return self.reply(200, {"instance_id":self.server.identity,"instances": instances if self.server.public or granted else [],
                                    "requires_pairing": self.server.restricted and not granted})
        self.reply(404, {})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))))
        if self.path == "/api/v1/consumer/pairings":
            self.server.pair_requests += 1
            return self.reply(201, {"id": "remote-pair", "device_code": "private-device-code",
                                   "user_code": "2468-ABCD", "expires_in": 90,
                                   "verification_path": self.server.verification})
        if self.path == "/api/v1/consumer/pairings/remote-pair/token":
            if body["device_code"] != "private-device-code":
                return self.reply(403, {})
            if not self.server.approved:
                return self.reply(202, {})
            return self.reply(200, {"access_token": "fixture-device-token"})
        self.reply(404, {})


@contextmanager
def ois(public=True, restricted=False):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Ois)
    server.url = f"http://127.0.0.1:{server.server_port}"
    server.product = "loom-oi"
    server.identity = "oi-example"
    server.verification = "/pair/remote-pair"
    server.public, server.restricted = public, restricted
    server.approved = False
    server.pair_requests = 0
    server.requests = []
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield server
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


class OiConnect(unittest.TestCase):
    def test_mixed_catalog_authorizes_existing_instance(self):
        with ois(True, True) as peer, Instance() as ra:
            def admin(method, path, body=None):
                return ra.api(method, path, body, token="admin-token")

            public = admin("POST", "oi/connect", {"url": peer.url})
            self.assertEqual(public["status"], "connected")
            self.assertTrue(public["authorization_available"])
            self.assertEqual(peer.pair_requests, 0)
            request = admin("POST", "oi/connect", {"url": peer.url, "authorize": True})
            self.assertEqual(request["status"], "authorization_required")
            peer.approved = True
            upgraded = admin("POST", f"oi/pairings/{request['pairing_id']}/complete", {})
            self.assertEqual(upgraded["instance"], public["instance"])
            self.assertFalse(upgraded["authorization_available"])

    def test_reject_manual_service_configuration(self):
        with ois() as peer, Instance() as ra:
            def admin(method, path, body=None):
                return ra.api(method, path, body, token="admin-token")
            admin("POST", "plugins", {"id":"office", "package":"internal-tools",
                                      "version":"2.0.0", "enabled":False})
            with self.assertRaises(HTTPError) as failure:
                admin("PATCH", "settings/office", {"transport":"oi-http", "ois_instance_id":peer.identity,
                       "base_url":peer.url, "catalog_service":"catalog"})
            self.assertIn(failure.exception.code, [400, 422])
            failure.exception.close()
            self.assertEqual(peer.requests, [])

    def test_url_only_discovery_and_reuse(self):
        with ois() as peer, Instance({"LOOM_OI_LOCAL_URL": peer.url}) as ra:
            def link():
                return ra.api("POST", "oi/connect", {"url":peer.url+"/"}, token="admin-token")
            with self.assertRaises(HTTPError) as err:
                ra.api("GET","oi/local")
            self.assertEqual(err.exception.code,403)
            err.exception.close()
            candidates=ra.api("GET","oi/local",token="admin-token")["candidates"]
            self.assertIn((peer.url, False), [(c["url"], c["connected"]) for c in candidates])
            with ThreadPoolExecutor(max_workers=2) as pool:
                results=list(pool.map(lambda _: link(), range(2)))
            self.assertEqual(results[0]["instance"],results[1]["instance"])
            key=results[0]["instance"]
            self.assertTrue(ra.api("GET",f"plugins/{key}/discovery",token="admin-token")["healthy"])
            self.assertEqual([p["id"] for p in ra.api("GET","plugins",token="admin-token")
                              if p["package"]=="internal-tools"],[key])
            self.assertTrue(next(c for c in ra.api("GET","oi/local",token="admin-token")["candidates"]
                                 if c["url"]==peer.url)["connected"])
            self.assertFalse(any(auth for _,auth in peer.requests))
            self.assertEqual(peer.pair_requests,0)

    def test_protected_pair_survives_restart_and_pins_origin(self):
        with ois(False,True) as peer, ois(False,True) as alias, Instance() as ra:
            admin=lambda m,p,b=None:ra.api(m,p,b,token="admin-token")
            pending=admin("POST","oi/connect",{"url":peer.url})
            self.assertEqual(pending["status"],"authorization_required")
            self.assertEqual(pending["verification_url"],peer.url+peer.verification)
            self.assertNotIn("private-device-code",str(pending))
            pk=pending["pairing_id"]
            self.assertEqual(admin("POST","oi/connect",{"url":peer.url})["pairing_id"],pk)
            self.assertEqual(peer.pair_requests,1)
            path=f"oi/pairings/{pk}/complete"
            self.assertEqual(admin("POST",path,{})["status"],"pending")
            ra.stop()
            ra.start()
            peer.approved=True
            result=admin("POST",path,{})
            key=result["instance"]
            self.assertEqual(admin("POST",path,{})["instance"],key)
            settings=admin("GET",f"settings/{key}")
            self.assertEqual(settings["base_url"],peer.url)
            self.assertNotIn("fixture-device-token",json.dumps(settings))
            self.assertIn(("/api/v1/consumer/instances","Bearer fixture-device-token"),peer.requests)
            # An alternate origin can only refer us to the original binding.
            self.assertEqual(admin("POST","oi/connect",{"url":alias.url})["url"],peer.url)
            self.assertFalse(any(auth for _,auth in alias.requests))
            # A replacement process at the original URL may not claim the paired bearer.
            peer.identity = "oi-replacement"
            count=len(peer.requests)
            with self.assertRaises(HTTPError) as err:
                admin("POST","oi/connect",{"url":peer.url})
            self.assertEqual(err.exception.code,409)
            err.exception.close()
            self.assertTrue(all(not auth for _,auth in peer.requests[count:]))

    def test_invalid_advertisement_and_cross_origin_approval(self):
        with ois(False,True) as peer, Instance() as ra:
            peer.product="something-else"
            with self.assertRaises(HTTPError) as err:
                ra.api("POST","oi/connect",{"url":peer.url},token="admin-token")
            err.exception.close()
            peer.product="loom-oi"
            peer.verification="//untrusted.example/approve"
            with self.assertRaises(HTTPError) as err:
                ra.api("POST","oi/connect",{"url":peer.url},token="admin-token")
            err.exception.close()
            self.assertFalse(any(p["package"]=="internal-tools" for p in
                                 ra.api("GET","plugins",token="admin-token")))
