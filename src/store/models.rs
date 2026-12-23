use super::{Connection, Result, Store, StoreError};
use crate::config::Provider;
use base64::{engine::general_purpose::STANDARD, Engine};
use chacha20poly1305::{
    aead::{Aead, AeadCore, KeyInit, OsRng, Payload},
    XChaCha20Poly1305, XNonce,
};
use loom_core::db::{OptionalExtension, params};
use serde_json::Value;
use std::{collections::BTreeMap, env};

// API and worker processes share one HOME. Every route change commits with a
// newer version in the same transaction, so each process can tell whether its
// in-memory copy is behind the committed routes before it resolves one.
const VERSION_KEY: &str = "model_routes_version";

fn route_id(id: &str) -> Result<&str> {
    let id = id.trim();
    if id.is_empty() || id.len() > 64 {
        return Err(StoreError::Invalid("model route id must be 1-64 bytes".into()));
    }
    if !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') {
        return Err(StoreError::Invalid(
            "model route id may use lowercase letters, digits, '-' and '_'".into(),
        ));
    }
    Ok(id)
}

fn decode_doc(raw: String) -> Result<Provider> {
    let value: Value = serde_json::from_str(&raw)?;
    let mut provider = serde_json::from_value::<Provider>(value)?;
    provider.api_key = None;
    Ok(provider)
}

fn encryption_key() -> Result<Vec<u8>> {
    let value = env::var("LOOM_MODEL_SECRET_KEY").map_err(|_| {
        StoreError::Invalid("direct route credentials require LOOM_MODEL_SECRET_KEY".into())
    })?;
    let key = STANDARD
        .decode(value.trim())
        .map_err(|_| StoreError::Invalid("LOOM_MODEL_SECRET_KEY must be base64".into()))?;
    if key.len() != 32 {
        return Err(StoreError::Invalid(
            "LOOM_MODEL_SECRET_KEY must decode to 32 bytes".into(),
        ));
    }
    Ok(key)
}

fn seal(id: &str, key: &[u8], secret: &str) -> Result<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| StoreError::Storage("route credential cipher rejected the key".into()))?;
    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let data = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: secret.as_bytes(),
                aad: id.as_bytes(),
            },
        )
        .map_err(|_| StoreError::Storage("route credential encryption failed".into()))?;
    let mut sealed = nonce.to_vec();
    sealed.extend(data);
    Ok(sealed)
}

fn unseal(id: &str, key: &[u8], sealed: &[u8]) -> Result<String> {
    if sealed.len() <= 24 {
        return Err(StoreError::Invalid("model route credential is truncated".into()));
    }
    let (nonce, data) = sealed.split_at(24);
    let cipher = XChaCha20Poly1305::new_from_slice(key)
        .map_err(|_| StoreError::Storage("route credential cipher rejected the key".into()))?;
    let secret = cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: data,
                aad: id.as_bytes(),
            },
        )
        .map_err(|_| StoreError::Invalid("model route credential authentication failed".into()))?;
    String::from_utf8(secret)
        .map_err(|_| StoreError::Invalid("model route credential is not UTF-8".into()))
}

fn version(c: &Connection) -> Result<u64> {
    let committed: Option<String> = c
        .query_row(
            "SELECT value FROM instance_settings WHERE name=?1",
            params![VERSION_KEY],
            |r| r.get(0),
        )
        .optional()?;
    Ok(committed.and_then(|v| v.parse().ok()).unwrap_or(0))
}

fn bump_version(c: &Connection) -> Result<()> {
    c.execute(
        "INSERT OR IGNORE INTO instance_settings(name,value) VALUES(?1,'0')",
        params![VERSION_KEY],
    )?;
    c.execute(
        "UPDATE instance_settings SET value=CAST(value AS INTEGER)+1 WHERE name=?1",
        params![VERSION_KEY],
    )?;
    Ok(())
}

impl Store {
    pub(crate) fn import_model_routes(&self, routes: &BTreeMap<String, Provider>) -> Result<()> {
        self.tx(|c| {
            let empty: bool = c
                .query_row("SELECT NOT EXISTS(SELECT 1 FROM model_routes)", [], |r| r.get(0))
                .optional()?
                .unwrap_or(true);
            if !empty {
                return Ok(());
            }
            let mut imported = 0;
            for (id, provider) in routes {
                imported += c.execute(
                    "INSERT OR IGNORE INTO model_routes(id,doc,secret) VALUES(?1,?2,NULL)",
                    params![id, serde_json::to_string(provider)?],
                )?;
            }
            if imported > 0 {
                bump_version(c)?;
            }
            Ok(())
        })
    }

    pub(crate) fn list_model_routes(&self) -> Result<Vec<(String, Provider, bool)>> {
        self.read(|c| {
            let rows = c
                .prepare("SELECT id,doc,secret FROM model_routes ORDER BY id")?;
            let mapped = rows.query_map([], |r| {
                let id: String = r.get(0)?;
                let doc: String = r.get(1)?;
                let secret: Option<Vec<u8>> = r.get(2)?;
                Ok((id, doc, secret.is_some_and(|s| !s.is_empty())))
            })?;
            let mut routes = vec![];
            for row in mapped {
                let (id, doc, has_secret) = row?;
                routes.push((id, decode_doc(doc)?, has_secret));
            }
            Ok(routes)
        })
    }

    /// The version of the last committed route change.
    pub(crate) fn model_routes_version(&self) -> Result<u64> {
        self.read(version)
    }

    /// Routes and their version from one consistent read. Direct credentials
    /// are unsealed here so callers never handle ciphertext.
    pub(crate) fn load_model_routes(&self) -> Result<(u64, BTreeMap<String, Provider>)> {
        self.read(|c| {
            let snapshot = c.unchecked_transaction()?;
            let version = version(&snapshot)?;
            let rows = snapshot.prepare("SELECT id,doc,secret FROM model_routes ORDER BY id")?;
            let mapped = rows.query_map([], |r| {
                let id: String = r.get(0)?;
                let doc: String = r.get(1)?;
                let secret: Option<Vec<u8>> = r.get(2)?;
                Ok((id, doc, secret))
            })?;
            let mut routes = BTreeMap::new();
            for row in mapped {
                let (id, doc, secret) = row?;
                let mut provider = decode_doc(doc)?;
                if let Some(sealed) = secret.filter(|s| !s.is_empty()) {
                    provider.api_key = Some(unseal(&id, &encryption_key()?, &sealed)?);
                }
                routes.insert(id, provider);
            }
            drop(rows);
            snapshot.commit()?;
            Ok((version, routes))
        })
    }

    pub(crate) fn save_model_route(
        &self,
        id: &str,
        provider: &Provider,
        api_key: Option<&str>,
    ) -> Result<Provider> {
        let id = route_id(id)?;
        let mut stored = provider.clone();
        stored.api_key = None;
        let sealed_key = api_key
            .map(|value| seal(id, &encryption_key()?, value))
            .transpose()?;
        self.tx(|c| {
            let changed = c.execute(
                "INSERT INTO model_routes(id,doc,secret) VALUES(?1,?2,?3)
                 ON CONFLICT(id) DO UPDATE SET doc=excluded.doc,secret=excluded.secret",
                params![id, serde_json::to_string(&stored)?, sealed_key],
            )?;
            if changed == 0 {
                return Err(StoreError::Storage("model route was not saved".into()));
            }
            bump_version(c)?;
            Ok(stored)
        })
    }

    pub(crate) fn delete_model_route(&self, id: &str) -> Result<()> {
        let id = route_id(id)?;
        self.tx(|c| {
            let changed = c.execute("DELETE FROM model_routes WHERE id=?1", params![id])?;
            if changed == 0 {
                return Err(StoreError::NotFound);
            }
            bump_version(c)?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> Provider {
        Provider {
            base_url: "http://127.0.0.1:3430/v1".into(),
            model: "lane".into(),
            api_key_env: None,
            images: false,
            replay_reasoning: true,
            api_key: None,
        }
    }

    #[test]
    fn authenticates_route_credential_with_route_id() {
        let key = [7u8; 32];
        let mut sealed = seal("free", &key, "fixture-key").unwrap();
        assert_eq!(unseal("free", &key, &sealed).unwrap(), "fixture-key");
        assert!(unseal("other", &key, &sealed).is_err());
        sealed[24] ^= 1;
        assert!(unseal("free", &key, &sealed).is_err());
    }

    #[test]
    fn imports_then_replaces_persisted_route_without_documenting_secret() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("loom.db")).unwrap();
        let mut initial = BTreeMap::new();
        initial.insert("chat".into(), provider());
        store.import_model_routes(&initial).unwrap();
        store.import_model_routes(&initial).unwrap();

        assert_eq!(store.list_model_routes().unwrap().len(), 1);
        assert!(store.load_model_routes().unwrap().1["chat"].api_key.is_none());

        unsafe {
            env::set_var("LOOM_MODEL_SECRET_KEY", STANDARD.encode([7u8; 32]));
        }
        let saved = store.save_model_route("free", &provider(), Some("fixture-key")).unwrap();
        assert!(saved.api_key.is_none());
        let (_, loaded, has_secret) = store.list_model_routes().unwrap().into_iter().find(|(id, _, _)| id == "free").unwrap();
        assert!(loaded.api_key.is_none());
        assert!(has_secret);
        assert_eq!(
            store.load_model_routes().unwrap().1["free"].api_key.as_deref(),
            Some("fixture-key")
        );

        let doc: String = store
            .read(|c| {
                c.query_row("SELECT doc FROM model_routes WHERE id='free'", [], |r| r.get(0))
                    .map_err(From::from)
            })
            .unwrap();
        assert!(!doc.contains("fixture-key"));
        let secret: Vec<u8> = store
            .read(|c| {
                c.query_row("SELECT secret FROM model_routes WHERE id='free'", [], |r| r.get(0))
                    .map_err(From::from)
            })
            .unwrap();
        assert!(secret.len() > 24);
        assert!(!secret.windows(11).any(|part| part == b"fixture-key"));

        store.delete_model_route("free").unwrap();
        assert!(store.delete_model_route("free").is_err());
        assert!(!store.load_model_routes().unwrap().1.contains_key("free"));
    }

    #[test]
    fn every_route_change_commits_with_a_newer_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loom.db");
        let store = Store::open(&path).unwrap();
        assert_eq!(store.model_routes_version().unwrap(), 0);
        let mut seed = BTreeMap::new();
        seed.insert("chat".into(), provider());
        store.import_model_routes(&seed).unwrap();
        assert_eq!(store.model_routes_version().unwrap(), 1);

        // Another process sharing the HOME opens its own connection.
        let peer = Store::open(&path).unwrap();
        assert_eq!(peer.model_routes_version().unwrap(), 1);
        peer.import_model_routes(&seed).unwrap();
        assert_eq!(peer.model_routes_version().unwrap(), 1);

        let mut replacement = provider();
        replacement.base_url = "http://127.0.0.1:3431/v1".into();
        peer.save_model_route("chat", &replacement, None).unwrap();
        assert_eq!(store.model_routes_version().unwrap(), 2);
        assert_eq!(
            store.load_model_routes().unwrap(),
            (2, BTreeMap::from([("chat".into(), replacement)]))
        );

        store.delete_model_route("chat").unwrap();
        assert_eq!(peer.model_routes_version().unwrap(), 3);
        assert_eq!(peer.load_model_routes().unwrap(), (3, BTreeMap::new()));
    }
}
