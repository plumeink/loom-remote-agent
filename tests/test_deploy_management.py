"""The distribution must require explicit, consistent grants for each publication."""

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import deploy

POLICY = {
    "caller_agents": ["a"],
    "agents": ["b"],
    "actions": ["get_agent", "update_agent"],
    "fields": ["description"],
}


class DeploymentManagement(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.state = Path(temp.name)
        self.ois = self.state / "ois" / "ois.yaml"
        self.exports = self.state / "ra" / "exports.json"

    def init(self, **kwargs):
        deploy.initialize(
            self.state, self.state / "work", "http://127.0.0.1:25220", **kwargs
        )
        return json.loads(self.ois.read_text())

    def entries(self):
        return deploy.endpoint(
            "realm", "origin", "owner", json.loads(self.exports.read_text())
        )["entries"]

    def test_no_implicit_grant(self):
        config = self.init()
        self.assertEqual([g["app"] for g in config["instance_grants"]], ["code-mode"])
        self.assertNotIn("services", config)
        self.assertEqual(self.entries(), [])
        self.assertIn("redis_url_env", config["core"]["peers"]["ra-main"])
        with self.assertRaises(ValueError):
            self.init(management=POLICY)
        self.assertEqual(self.init(), config)

    def test_first_publication_survives_restart(self):
        config = self.init(home=True, management=POLICY)
        self.assertEqual(self.init(), config)
        self.assertNotEqual(
            (self.state / "ois/consumer-token").read_text(),
            (self.state / "ois/home-token").read_text(),
        )
        self.assertNotIn(
            "OI_HOME", json.loads((self.state / "ra/env.json").read_text())
        )
        peer = config["core"]["peers"]["ra-main"]
        self.assertTrue(peer["forward_caller"])
        self.assertNotIn("redis_url_env", peer)
        entries = self.entries()
        self.assertEqual(len(entries), len(POLICY["actions"]) + 3)
        for item in entries:
            source = item["expected_source"]
            grant, = [g for g in config["instance_grants"]
                      if (g["channel"], g["app"]) == (source["channel"], source["app"])]
            self.assertEqual(item["action"], source["action"])
            self.assertIn(item["action"], grant["actions"])
            self.assertEqual(item["instance_ref"], deploy.local_ref(source["channel"], source["app"]))
            self.assertEqual(item["principal"], "consumer:" + item["instance_ref"] + ":" + grant["access"]["credential_env"])
            if source["app"] == "remote-agent":
                self.assertIn(item["action"], POLICY["actions"])
                self.assertEqual(item["caller_peer"], "ra-main")
                for field in ("caller_agents", "fields", "agents"):
                    self.assertEqual(item[field], POLICY[field])
        with self.assertRaises(ValueError):
            self.init(management={**POLICY, "caller_agents": ["other"]})

    def test_existing_ois_cannot_supply_a_missing_publication_policy(self):
        config = self.init()
        self.exports.unlink()
        config["instance_grants"].append({"app": "ra-home", "access": {"credential_env": "OI_ACCESS"}})
        self.ois.write_text(json.dumps(config))
        for flags in ({}, {"home": True}, {"management": POLICY}):
            with self.subTest(flags=flags):
                with self.assertRaisesRegex(ValueError, "Missing ra/exports.json"):
                    self.init(**flags)
                self.assertFalse(self.exports.exists())
                self.assertEqual(json.loads(self.ois.read_text()), config)

    def test_saved_policy_cannot_reuse_the_consumer_credential(self):
        self.init()
        self.exports.write_text(json.dumps({"home": "OI_ACCESS", "management": None}))
        with self.assertRaisesRegex(ValueError, "OI_HOME"):
            self.init()
        with self.assertRaisesRegex(ValueError, "OI_HOME"):
            self.entries()

    def test_missing_ois_configuration_is_not_regenerated_on_restart(self):
        self.init(home=True)
        self.ois.unlink()
        with self.assertRaisesRegex(ValueError, "Missing ois/ois.yaml"):
            self.init()
        self.assertFalse(self.ois.exists())

    def test_inconsistent_ois_binding_is_rejected_without_rewriting_it(self):
        config = self.init(home=True)
        next(g for g in config["instance_grants"] if g["app"] == "ra-home")["access"]["credential_env"] = "OI_ACCESS"
        self.ois.write_text(json.dumps(config))
        with self.assertRaisesRegex(ValueError, "does not match ois/ois.yaml"):
            self.init()
        self.assertEqual(json.loads(self.ois.read_text()), config)

    def test_management_requires_a_matching_trusted_peer_on_restart(self):
        config = self.init(management=POLICY)
        del config["core"]["peers"]["ra-main"]["forward_caller"]
        self.ois.write_text(json.dumps(config))
        with self.assertRaisesRegex(ValueError, "does not match ois/ois.yaml"):
            self.init()

    def test_pinned_sources_only_go_to_install_plugin(self):
        pins = {"example": {"1.0": "1" * 64}}
        self.init(
            management={
                **POLICY,
                "read_fields": ["description"],
                "actions": ["get_agent", "install_plugin"],
                "packages": ["example"],
                "source_digests": pins,
            }
        )
        read, install = self.entries()
        self.assertEqual(read["read_fields"], ["description"])
        self.assertNotIn("source_digests", read)
        self.assertEqual(install["source_digests"], pins)

    def test_policy_requires_specific_actions_and_credentials(self):
        for change in (
            {"caller_agents": []},
            {"caller_agents": ["*"]},
            {"actions": ["admin"]},
            {"actions": ["get_agent", "get_agent"]},
            {"fields": "description"},
            {"allow_created_agents": 1},
            {"service_principal": True},
            {"owner": "other"},
            {"delegate": {"owner": "other"}, "actions": ["create_agent"]},
            {"delegate": {"workspace_policy": "all"}},
            {"actions": ["install_plugin"]},
            {"source_digests": {"none": {"1": "0" * 64}}},
        ):
            with (
                self.subTest(change=change),
                self.assertRaises((TypeError, ValueError)),
            ):
                deploy.management_policy({**POLICY, **change})


if __name__ == "__main__":
    unittest.main()
