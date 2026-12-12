use super::*;
use loom_core::db::TransactionBehavior;

const WEBUI_MANIFEST: &str = include_str!("bundled/webui/plugin.yaml");
const WEBUI_ENTRYPOINT: &str = include_str!("bundled/webui/plugin.lua");
const WEBUI_VERSION: &str = "1.15.0";
const WEBUI_1_2_ASSETS: &[&str] = &[
    "index.html",
    "app.css",
    "app.js",
    "desk.js",
    "shell.js",
    "richtext.js",
    "chat-flow.css",
    "desk-workspace.css",
];
const WEBUI_1_7_ADDITIONS: &[&str] = &[
    "usage.js",
    "console-shell.css",
    "avatar-original.webp",
    "avatar-moods.webp",
    "avatar-studio.webp",
    "avatar-seasons.webp",
];
// Historical manifests are compared in declaration order, not embed order.
const WEBUI_1_9_ASSETS: &[&str] = &[
    "index.html",
    "app.css",
    "app.js",
    "workspaces.js",
    "desk.js",
    "shell.js",
    "richtext.js",
    "chat-flow.css",
    "desk-workspace.css",
    "usage.js",
    "console-shell.css",
    "avatar-original.webp",
    "avatar-moods.webp",
    "avatar-studio.webp",
    "avatar-seasons.webp",
];
const WEBUI_1_10_ADDITIONS: &[&str] =
    &["agent-tools.js", "agent-settings.js", "agent-settings.css"];
const WEBUI_1_11_ASSETS: &[&str] = &[
    "index.html",
    "app.css",
    "app.js",
    "workspaces.js",
    "desk.js",
    "shell.js",
    "richtext.js",
    "chat-flow.css",
    "desk-workspace.css",
    "usage.js",
    "console-shell.css",
    "agent-tools.js",
    "agent-settings.js",
    "agent-settings.css",
    "appearance.js",
    "appearance.css",
    "thread-cat-anime.webp",
    "thread-cat-bean.webp",
    "thread-cat-full.webp",
    "thread-dog-anime.webp",
    "thread-dog-bean.webp",
    "thread-dog-full.webp",
    "thread-sheep-anime.webp",
    "thread-sheep-bean.webp",
    "thread-sheep-full.webp",
    "thread-lion-anime.webp",
    "thread-lion-bean.webp",
    "thread-lion-full.webp",
];

fn webui_1_13_assets() -> Value {
    let mut assets = WEBUI_1_11_ASSETS.to_vec();
    let first_avatar = assets.partition_point(|name| !name.ends_with(".webp"));
    assets.insert(first_avatar, "motion.css");
    json!(assets)
}

macro_rules! webui_webp {
    ($name:literal) => {
        (
            $name,
            "image/webp",
            include_bytes!(concat!("bundled/webui/", $name)),
        )
    };
}

type WebAsset = (&'static str, &'static str, &'static [u8]);

macro_rules! webui_font {
    ($name:literal) => {
        (
            concat!("fonts/", $name),
            "font/woff2",
            include_bytes!(concat!("webui/fonts/", $name)),
        )
    };
}

const WEBUI_FONTS: &[WebAsset] = include!("bundled/webui_fonts.in");
const WEBUI_ASSETS: &[WebAsset] = &[
    (
        "fonts.css",
        "text/css; charset=utf-8",
        include_bytes!("bundled/webui/fonts.css"),
    ),
    (
        "fonts/inter-OFL.txt",
        "text/plain; charset=utf-8",
        include_bytes!("bundled/webui/fonts/inter-OFL.txt"),
    ),
    (
        "fonts/noto-sans-sc-OFL.txt",
        "text/plain; charset=utf-8",
        include_bytes!("bundled/webui/fonts/noto-sans-sc-OFL.txt"),
    ),
    (
        "agent-tools.js",
        "text/javascript; charset=utf-8",
        include_bytes!("bundled/webui/agent-tools.js"),
    ),
    (
        "agent-settings.js",
        "text/javascript; charset=utf-8",
        include_bytes!("bundled/webui/agent-settings.js"),
    ),
    (
        "agent-settings.css",
        "text/css; charset=utf-8",
        include_bytes!("bundled/webui/agent-settings.css"),
    ),
    (
        "workspaces.js",
        "text/javascript; charset=utf-8",
        include_bytes!("bundled/webui/workspaces.js"),
    ),
    (
        "index.html",
        "text/html; charset=utf-8",
        include_bytes!("bundled/webui/index.html"),
    ),
    (
        "app.css",
        "text/css; charset=utf-8",
        include_bytes!("bundled/webui/app.css"),
    ),
    (
        "app.js",
        "text/javascript; charset=utf-8",
        include_bytes!("bundled/webui/app.js"),
    ),
    (
        "desk.js",
        "text/javascript; charset=utf-8",
        include_bytes!("bundled/webui/desk.js"),
    ),
    (
        "shell.js",
        "text/javascript; charset=utf-8",
        include_bytes!("bundled/webui/shell.js"),
    ),
    (
        "richtext.js",
        "text/javascript; charset=utf-8",
        include_bytes!("bundled/webui/richtext.js"),
    ),
    (
        "usage.js",
        "text/javascript; charset=utf-8",
        include_bytes!("bundled/webui/usage.js"),
    ),
    (
        "chat-flow.css",
        "text/css; charset=utf-8",
        include_bytes!("bundled/webui/chat-flow.css"),
    ),
    (
        "desk-workspace.css",
        "text/css; charset=utf-8",
        include_bytes!("bundled/webui/desk-workspace.css"),
    ),
    (
        "console-shell.css",
        "text/css; charset=utf-8",
        include_bytes!("bundled/webui/console-shell.css"),
    ),
    (
        "appearance.js",
        "text/javascript; charset=utf-8",
        include_bytes!("bundled/webui/appearance.js"),
    ),
    (
        "appearance.css",
        "text/css; charset=utf-8",
        include_bytes!("bundled/webui/appearance.css"),
    ),
    (
        "motion.css",
        "text/css; charset=utf-8",
        include_bytes!("bundled/webui/motion.css"),
    ),
    webui_webp!("thread-cat-anime.webp"),
    webui_webp!("thread-cat-bean.webp"),
    webui_webp!("thread-cat-full.webp"),
    webui_webp!("thread-dog-anime.webp"),
    webui_webp!("thread-dog-bean.webp"),
    webui_webp!("thread-dog-full.webp"),
    webui_webp!("thread-sheep-anime.webp"),
    webui_webp!("thread-sheep-bean.webp"),
    webui_webp!("thread-sheep-full.webp"),
    webui_webp!("thread-lion-anime.webp"),
    webui_webp!("thread-lion-bean.webp"),
    webui_webp!("thread-lion-full.webp"),
];

const OFFICIAL: &[(&str, &str, &str)] = &[
    (
        "workspace",
        include_str!("bundled/workspace/plugin.yaml"),
        include_str!("bundled/workspace/plugin.lua"),
    ),
    (
        "internal-tools",
        include_str!("bundled/internal-tools/plugin.yaml"),
        include_str!("bundled/internal-tools/plugin.lua"),
    ),
    (
        "compaction",
        include_str!("bundled/compaction/plugin.yaml"),
        include_str!("bundled/compaction/plugin.lua"),
    ),
    (
        "goal",
        include_str!("bundled/goal/plugin.yaml"),
        include_str!("bundled/goal/plugin.lua"),
    ),
    (
        "composer-suggestions",
        include_str!("bundled/composer-suggestions/plugin.yaml"),
        include_str!("bundled/composer-suggestions/plugin.lua"),
    ),
    ("webui", WEBUI_MANIFEST, WEBUI_ENTRYPOINT),
];

pub(super) fn is_official(package: &Value) -> bool {
    OFFICIAL.iter().any(|(id, manifest, code)| {
        package["id"] == *id
            && package["code"]
                .as_str()
                .is_some_and(|s| s.lines().eq(code.lines()))
            && serde_yaml::from_str::<Value>(manifest).is_ok_and(|v| v == package["manifest"])
    })
}

// Publish complete files once. Restarts preserve the selected version and enabled state.
fn seed(path: &Path, bytes: &[u8]) -> R<()> {
    if path.exists() {
        return Ok(());
    }
    store::write(path, bytes)
}
impl Catalog {
    pub fn package_index(&self) -> R<Value> {
        let mut entries = Vec::new();
        for package in self.all("package")? {
            let official = is_official(&package);
            entries.push(json!({"id":package["id"],"version":package["version"],
                "description":package["manifest"]["description"],"official":official}));
        }
        Ok(json!(entries))
    }
    pub(super) fn seed_official(&self) -> R<()> {
        let mut db = self.db()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(err)?;
        for &(id, manifest, code) in OFFICIAL {
            let version = if id == "webui" {
                WEBUI_VERSION
            } else {
                "1.0.0"
            };
            let pkg = PathBuf::from("packages").join(id).join(version);
            seed(&safe(&self.home, &pkg.join("plugin.lua"))?, code.as_bytes())?;
            seed(
                &safe(&self.home, &pkg.join("plugin.yaml"))?,
                manifest.as_bytes(),
            )?;
            if id == "internal-tools" {
                // Each configured OIS has its own explicitly enabled instance.
                continue;
            }
            if id == "webui" {
                for &(name, _, body) in WEBUI_ASSETS.iter().chain(WEBUI_FONTS) {
                    seed(&safe(&self.home, &pkg.join(name))?, body)?;
                }
            }
            let instance = json!({"apiVersion":"loom/v1alpha1","kind":"PluginInstance","id":id,"package":id,"version":version,"enabled":true});
            let p = safe(
                &self.home,
                &PathBuf::from("plugins").join(id).join("instance.yaml"),
            )?;
            if id == "webui" && p.is_file() {
                self.upgrade_webui_instance(&p)?;
            }
            seed(
                &p,
                serde_yaml::to_string(&instance).map_err(err)?.as_bytes(),
            )?;
        }
        tx.commit().map_err(err)
    }
    fn upgrade_webui_instance(&self, path: &Path) -> R<()> {
        // Existing installations retain membership, ownership and enabled state.
        let Ok(mut instance) = serde_yaml::from_str::<Value>(&self.file(path)?) else {
            return Ok(());
        };
        if instance["id"] != "webui" || instance["package"] != "webui" {
            return Ok(());
        }
        let (version, assets) = match instance["version"].as_str() {
            Some("1.0.0") => ("1.0.0", json!(["index.html", "app.css", "app.js"])),
            Some("1.1.0") => (
                "1.1.0",
                json!(["index.html", "app.css", "app.js", "desk.js"]),
            ),
            Some("1.2.0") => ("1.2.0", json!(WEBUI_1_2_ASSETS)),
            Some("1.3.0") => ("1.3.0", json!([WEBUI_1_2_ASSETS, &["usage.js"]].concat())),
            Some(
                version @ ("1.4.0" | "1.4.1" | "1.4.2" | "1.4.3" | "1.4.4" | "1.5.0" | "1.6.0"
                | "1.6.1" | "1.6.2" | "1.6.3"),
            ) => (
                version,
                json!([WEBUI_1_2_ASSETS, &["usage.js", "console-shell.css"]].concat()),
            ),
            Some(version @ ("1.7.0" | "1.7.1" | "1.8.0" | "1.8.1")) => (
                version,
                json!([WEBUI_1_2_ASSETS, WEBUI_1_7_ADDITIONS].concat()),
            ),
            Some(version @ ("1.9.0" | "1.9.1")) => (version, json!(WEBUI_1_9_ASSETS)),
            Some("1.10.0") => (
                "1.10.0",
                json!([WEBUI_1_9_ASSETS, WEBUI_1_10_ADDITIONS].concat()),
            ),
            Some(version @ ("1.11.0" | "1.12.0")) => (version, json!(WEBUI_1_11_ASSETS)),
            Some(version @ ("1.13.0" | "1.14.0" | "1.14.1")) => (version, webui_1_13_assets()),
            _ => return Ok(()),
        };
        let legacy = self.home.join("packages/webui").join(version);
        let mut expected = serde_yaml::from_str::<Value>(WEBUI_MANIFEST).map_err(err)?;
        expected["version"] = json!(version);
        expected["webui"]["assets"] = assets;
        if self
            .file(&legacy.join("plugin.yaml"))
            .ok()
            .and_then(|s| serde_yaml::from_str::<Value>(&s).ok())
            == Some(expected)
            && self
                .file(&legacy.join("plugin.lua"))
                .is_ok_and(|s| s.lines().eq(WEBUI_ENTRYPOINT.lines()))
        {
            instance["version"] = json!(WEBUI_VERSION);
            instance.as_object_mut().unwrap().remove("revision");
            store::write(
                path,
                serde_yaml::to_string(&instance).map_err(err)?.as_bytes(),
            )?;
        }
        Ok(())
    }
    pub fn webui_asset(&self, name: &str) -> R<Option<(&'static str, &'static [u8])>> {
        let Some(&(_, content_type, body)) =
            WEBUI_ASSETS.iter().chain(WEBUI_FONTS).find(|a| a.0 == name)
        else {
            return Ok(None);
        };
        let instance = self.get("plugin", "webui")?;
        if instance["enabled"] != true
            || instance["package"] != "webui"
            || instance["version"] != WEBUI_VERSION
        {
            return Ok(None);
        }
        // An existing HOME may already have a package with this name and version.
        // Only the official entrypoint and manifest can activate the compiled assets.
        let package = self.package_for(&instance)?;
        if !string(&package, "code")?
            .lines()
            .eq(WEBUI_ENTRYPOINT.lines())
            || package["manifest"] != serde_yaml::from_str::<Value>(WEBUI_MANIFEST).map_err(err)?
        {
            return Ok(None);
        }
        Ok(Some((content_type, body)))
    }
    fn strategy(
        &self,
        instance: &str,
        registration: &str,
        input: &Value,
    ) -> R<Option<(Value, Value)>> {
        let i = self.get("plugin", instance)?;
        if i["enabled"] != true {
            return Ok(None);
        }
        let package = self.package_for(&i)?;
        let settings = self.get("settings", instance).unwrap_or(json!({}));
        let revision = sha(&json!([
            i["revision"],
            package["revision"],
            settings.get("revision")
        ]));
        let result = lua::call_hook(
            string(&package, "code")?,
            registration,
            &json!({"instance":instance,"settings":settings}),
            input,
        )?;
        Ok(Some((
            json!({"instance":instance,"version":i["version"],"revision":revision}),
            result,
        )))
    }
    pub fn goal_strategy(&self, facts: &Value) -> R<Option<Value>> {
        let Some((mut meta, result)) = self.strategy("goal", "goal_strategy", facts)? else {
            return Ok(None);
        };
        let decision = string(&result, "decision")?;
        if !matches!(decision, "continue" | "wait" | "stop") {
            return Err("invalid: goal decision".into());
        }
        meta["decision"] = json!(decision);
        if decision == "continue" {
            meta["instruction"] = json!(string(&result, "instruction")?)
        }
        Ok(Some(meta))
    }
    pub fn suggestion_prompt(&self) -> R<Option<Value>> {
        self.text_strategy("composer-suggestions", "suggestion_prompt")
    }
    pub fn compaction_prompt(&self) -> R<Option<Value>> {
        self.text_strategy("compaction", "compaction_prompt")
    }
    fn text_strategy(&self, instance: &str, registration: &str) -> R<Option<Value>> {
        let Some((mut meta, result)) = self.strategy(instance, registration, &json!({}))? else {
            return Ok(None);
        };
        meta["prompt"] = json!(
            result
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| format!("invalid: {registration} must return a nonempty string"))?
        );
        Ok(Some(meta))
    }
    pub fn suggestion_access(&self, owner: &str, subject: &str) -> R<Value> {
        let settings = match self.get("settings", "composer-suggestions") {
            Ok(v) => v,
            Err(e) if e.starts_with("not found:") => json!({}),
            Err(e) => return Err(e),
        };
        let rule = &settings["principals"][owner][subject];
        Ok(json!({"enabled":rule["enabled"].as_bool().unwrap_or(true),
            "read_private":rule["read_private"].as_bool().unwrap_or(false),
            "timeout_ms":rule["timeout_ms"].as_u64().unwrap_or(15000),
            "max_samples_per_minute":rule["max_samples_per_minute"].as_u64().unwrap_or(30)}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn webui_serves_only_bundled_files_from_the_selected_official_package() {
        let home = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(home.path()).unwrap();
        let package_dir = home.path().join("packages/webui").join(WEBUI_VERSION);
        let manifest: Value = serde_yaml::from_str(WEBUI_MANIFEST).unwrap();
        assert_eq!(manifest["version"], WEBUI_VERSION);
        let assets = manifest["webui"]["assets"].as_array().unwrap();
        assert_eq!(assets.len(), WEBUI_ASSETS.len() + WEBUI_FONTS.len());
        for &(name, content_type, body) in WEBUI_ASSETS.iter().chain(WEBUI_FONTS) {
            assert!(assets.contains(&json!(name)), "unlisted WebUI asset {name}");
            assert_eq!(fs::read(package_dir.join(name)).unwrap(), body);
            if name.ends_with(".webp") {
                assert_eq!(content_type, "image/webp");
                assert!(body.len() >= 12 && body.starts_with(b"RIFF") && &body[8..12] == b"WEBP");
            }
            if name.ends_with(".woff2") {
                use sha2::{Digest, Sha256};
                assert_eq!(content_type, "font/woff2");
                assert!(body.starts_with(b"wOF2"));
                let hash = format!("{:x}", Sha256::digest(body));
                assert!(name.ends_with(&format!(".{}.woff2", &hash[..16])));
                assert!(include_str!("bundled/webui/fonts.css").contains(name));
            }
            assert_eq!(
                catalog.webui_asset(name).unwrap(),
                Some((content_type, body))
            );
        }
        fs::write(package_dir.join("app.js"), "untrusted").unwrap();
        assert_ne!(
            catalog.webui_asset("app.js").unwrap().unwrap().1,
            b"untrusted"
        );
        for path in ["plugin.lua", "../index.html", "foo/app.js", "%2e%2e/app.js"] {
            assert!(catalog.webui_asset(path).unwrap().is_none());
        }
        catalog
            .manage(
                "operator",
                true,
                "POST",
                "/api/plugins/webui/versions",
                json!({"version":"2.0.0","code":WEBUI_ENTRYPOINT}),
            )
            .await
            .unwrap();
        for selection in [
            json!({"version":"2.0.0"}),
            json!({"package":"goal","version":"1.0.0"}),
        ] {
            catalog
                .manage("operator", true, "PATCH", "/api/plugins/webui", selection)
                .await
                .unwrap();
            assert!(catalog.webui_asset("index.html").unwrap().is_none());
        }
    }

    #[test]
    fn official_webui_upgrade_preserves_disabled_instances_and_owner_scope() {
        for (version, assets) in [
            ("1.14.1", webui_1_13_assets()),
            ("1.14.0", webui_1_13_assets()),
            ("1.13.0", webui_1_13_assets()),
            ("1.12.0", json!(WEBUI_1_11_ASSETS)),
            ("1.11.0", json!(WEBUI_1_11_ASSETS)),
            (
                "1.10.0",
                json!([WEBUI_1_9_ASSETS, WEBUI_1_10_ADDITIONS].concat()),
            ),
            ("1.9.1", json!(WEBUI_1_9_ASSETS)),
            ("1.9.0", json!(WEBUI_1_9_ASSETS)),
            (
                "1.8.1",
                json!([WEBUI_1_2_ASSETS, WEBUI_1_7_ADDITIONS].concat()),
            ),
            (
                "1.8.0",
                json!([WEBUI_1_2_ASSETS, WEBUI_1_7_ADDITIONS].concat()),
            ),
            (
                "1.7.1",
                json!([WEBUI_1_2_ASSETS, WEBUI_1_7_ADDITIONS].concat()),
            ),
            (
                "1.7.0",
                json!([WEBUI_1_2_ASSETS, WEBUI_1_7_ADDITIONS].concat()),
            ),
            (
                "1.6.3",
                json!([WEBUI_1_2_ASSETS, &["usage.js", "console-shell.css"]].concat()),
            ),
            (
                "1.6.2",
                json!([WEBUI_1_2_ASSETS, &["usage.js", "console-shell.css"]].concat()),
            ),
            (
                "1.6.1",
                json!([WEBUI_1_2_ASSETS, &["usage.js", "console-shell.css"]].concat()),
            ),
            (
                "1.6.0",
                json!([WEBUI_1_2_ASSETS, &["usage.js", "console-shell.css"]].concat()),
            ),
            (
                "1.5.0",
                json!([WEBUI_1_2_ASSETS, &["usage.js", "console-shell.css"]].concat()),
            ),
            (
                "1.4.4",
                json!([WEBUI_1_2_ASSETS, &["usage.js", "console-shell.css"]].concat()),
            ),
            (
                "1.4.3",
                json!([WEBUI_1_2_ASSETS, &["usage.js", "console-shell.css"]].concat()),
            ),
            (
                "1.4.2",
                json!([WEBUI_1_2_ASSETS, &["usage.js", "console-shell.css"]].concat()),
            ),
            (
                "1.4.1",
                json!([WEBUI_1_2_ASSETS, &["usage.js", "console-shell.css"]].concat()),
            ),
            (
                "1.4.0",
                json!([WEBUI_1_2_ASSETS, &["usage.js", "console-shell.css"]].concat()),
            ),
            ("1.0.0", json!(["index.html", "app.css", "app.js"])),
            ("1.2.0", json!(WEBUI_1_2_ASSETS)),
            (
                "1.3.0",
                json!([
                    "index.html",
                    "app.css",
                    "app.js",
                    "desk.js",
                    "shell.js",
                    "richtext.js",
                    "chat-flow.css",
                    "desk-workspace.css",
                    "usage.js"
                ]),
            ),
            (
                "1.1.0",
                json!(["index.html", "app.css", "app.js", "desk.js"]),
            ),
        ] {
            let home = tempfile::tempdir().unwrap();
            let legacy = home.path().join("packages/webui").join(version);
            let mut manifest: Value = serde_yaml::from_str(WEBUI_MANIFEST).unwrap();
            manifest["version"] = json!(version);
            manifest["webui"]["assets"] = assets;
            store::write(
                &legacy.join("plugin.yaml"),
                serde_yaml::to_string(&manifest).unwrap().as_bytes(),
            )
            .unwrap();
            store::write(&legacy.join("plugin.lua"), WEBUI_ENTRYPOINT.as_bytes()).unwrap();
            let instance = json!({"id":"webui","package":"webui","version":version,"enabled":false,"allowed_owners":["qa"]});
            store::write(
                &home.path().join("plugins/webui/instance.yaml"),
                instance.to_string().as_bytes(),
            )
            .unwrap();
            let catalog = Catalog::open(home.path()).unwrap();
            let selected = catalog.get("plugin", "webui").unwrap();
            assert_eq!(selected["version"], WEBUI_VERSION);
            assert_eq!(selected["enabled"], false);
            assert_eq!(selected["allowed_owners"], instance["allowed_owners"]);
            assert!(catalog.webui_asset("desk.js").unwrap().is_none());
            assert!(catalog.webui_asset("motion.css").unwrap().is_none());
            assert!(
                catalog
                    .webui_asset("thread-cat-full.webp")
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn webui_upgrade_only_activates_unchanged_official_packages() {
        for (version, changed_file) in [
            ("1.9.0", Some("plugin.yaml")),
            ("1.9.0", Some("plugin.lua")),
            ("1.9.1", Some("plugin.yaml")),
            ("1.9.1", Some("plugin.lua")),
            ("1.9.1", None),
            ("1.10.0", Some("plugin.yaml")),
            ("1.10.0", Some("plugin.lua")),
            ("1.10.0", None),
            ("1.11.0", Some("plugin.yaml")),
            ("1.11.0", Some("plugin.lua")),
            ("1.11.0", None),
            ("1.12.0", Some("plugin.yaml")),
            ("1.12.0", Some("plugin.lua")),
            ("1.12.0", None),
            ("1.13.0", Some("plugin.yaml")),
            ("1.13.0", Some("plugin.lua")),
            ("1.13.0", None),
            ("1.14.0", None),
            ("1.14.1", Some("plugin.yaml")),
            ("1.14.1", Some("plugin.lua")),
            ("1.14.1", None),
        ] {
            let home = tempfile::tempdir().unwrap();
            let legacy = home.path().join("packages/webui").join(version);
            let mut manifest: Value = serde_yaml::from_str(WEBUI_MANIFEST).unwrap();
            manifest["version"] = json!(version);
            manifest["webui"]["assets"] = match version {
                "1.13.0" | "1.14.0" | "1.14.1" => webui_1_13_assets(),
                "1.11.0" | "1.12.0" => json!(WEBUI_1_11_ASSETS),
                "1.10.0" => json!([WEBUI_1_9_ASSETS, WEBUI_1_10_ADDITIONS].concat()),
                _ => json!(WEBUI_1_9_ASSETS),
            };
            let mut code = WEBUI_ENTRYPOINT.to_string();
            if changed_file == Some("plugin.yaml") {
                manifest["description"] = json!("Custom WebUI");
            } else if changed_file == Some("plugin.lua") {
                code.push_str("\n-- Custom WebUI");
            }
            store::write(
                &legacy.join("plugin.yaml"),
                serde_yaml::to_string(&manifest).unwrap().as_bytes(),
            )
            .unwrap();
            store::write(&legacy.join("plugin.lua"), code.as_bytes()).unwrap();
            let instance = json!({"id":"webui","package":"webui","version":version,"enabled":true,"allowed_owners":["qa"]});
            store::write(
                &home.path().join("plugins/webui/instance.yaml"),
                instance.to_string().as_bytes(),
            )
            .unwrap();
            let catalog = Catalog::open(home.path()).unwrap();
            let selected = catalog.get("plugin", "webui").unwrap();
            assert_eq!(selected["enabled"], true);
            assert_eq!(selected["allowed_owners"], instance["allowed_owners"]);
            if changed_file.is_some() {
                assert_eq!(selected["version"], version);
                assert!(catalog.webui_asset("index.html").unwrap().is_none());
                assert!(catalog.webui_asset("motion.css").unwrap().is_none());
            } else {
                assert_eq!(selected["version"], WEBUI_VERSION);
                assert!(catalog.webui_asset("index.html").unwrap().is_some());
                assert_eq!(
                    catalog.webui_asset("motion.css").unwrap().unwrap().0,
                    "text/css; charset=utf-8"
                );
                assert!(
                    catalog
                        .webui_asset("thread-cat-full.webp")
                        .unwrap()
                        .is_some()
                );
                assert!(
                    catalog
                        .webui_asset("avatar-original.webp")
                        .unwrap()
                        .is_none()
                );
            }
        }
    }

    #[test]
    fn preexisting_package_named_webui_cannot_claim_the_browser_route() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("packages/webui").join(WEBUI_VERSION);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("plugin.yaml"), WEBUI_MANIFEST).unwrap();
        fs::write(dir.join("plugin.lua"), "return function(loom) end").unwrap();
        let catalog = Catalog::open(home.path()).unwrap();
        assert!(catalog.webui_asset("index.html").unwrap().is_none());
    }

    #[tokio::test]
    async fn compaction_uses_the_enabled_lua_package_revision() {
        let home = tempfile::tempdir().unwrap();
        let catalog = Catalog::open(home.path()).unwrap();
        let original = catalog.compaction_prompt().unwrap().unwrap();
        assert_eq!(original["instance"], "compaction");
        assert!(
            original["prompt"]
                .as_str()
                .unwrap()
                .starts_with("Summarize")
        );
        let route = "/api/plugins/compaction";
        catalog
            .manage("operator", true, "PATCH", route, json!({"enabled":false}))
            .await
            .unwrap();
        drop(catalog);
        let catalog = Catalog::open(home.path()).unwrap();
        assert!(catalog.compaction_prompt().unwrap().is_none());
        let source = "return function(loom) loom.register_compaction_prompt(function() return 'Summarize failure evidence.' end) end";
        catalog
            .manage(
                "operator",
                true,
                "POST",
                "/api/plugins/compaction/versions",
                json!({"version":"2.0.0","code":source}),
            )
            .await
            .unwrap();
        catalog
            .manage(
                "operator",
                true,
                "PATCH",
                route,
                json!({"enabled":true,"version":"2.0.0"}),
            )
            .await
            .unwrap();
        let current = catalog.compaction_prompt().unwrap().unwrap();
        assert_eq!(current["version"], "2.0.0");
        assert_ne!(current["revision"], original["revision"]);
        assert_eq!(current["prompt"], "Summarize failure evidence.");
    }
}
