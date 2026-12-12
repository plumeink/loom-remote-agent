use crate::context;
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

fn location(home: &Path, owner: &str, id: &str) -> Result<PathBuf> {
    let uuid = Uuid::parse_str(id).context("invalid attachment id")?;
    Ok(home
        .join("artifacts")
        .join("images")
        .join(format!("{:x}", Sha256::digest(owner)))
        .join(uuid.to_string()))
}
pub fn put(home: &Path, owner: &str, body: &Value) -> Result<Value> {
    let mime = body["mime_type"].as_str().context("missing mime_type")?;
    let bytes = STANDARD.decode(body["data"].as_str().context("missing base64 data")?)?;
    context::image_part(mime, &bytes)?;
    let id = Uuid::new_v4().to_string();
    let mut data = mime.as_bytes().to_vec();
    data.push(b'\n');
    data.extend_from_slice(&bytes);
    if crate::database::shared() {
        crate::database::cluster()?.execute(
            "INSERT INTO shared_attachments(owner,id,body) VALUES(?,?,?)",
            loom_core::db::params![owner, id, data],
        )?;
        return Ok(json!({"id":id,"mime_type":mime,"size_bytes":bytes.len()}));
    }
    let path = location(home, owner, &id)?;
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension("pending");
    fs::write(&tmp, data)?;
    fs::rename(tmp, path)?;
    Ok(json!({"id":id,"mime_type":mime,"size_bytes":bytes.len()}))
}
pub fn read(home: &Path, owner: &str, id: &str) -> Result<Value> {
    let data: Vec<u8> = if crate::database::shared() {
        crate::database::cluster()?
            .query_row(
                "SELECT body FROM shared_attachments WHERE owner=? AND id=?",
                [owner, id],
                |r| r.get(0),
            )
            .context("attachment not accessible")?
    } else {
        fs::read(location(home, owner, id)?).context("attachment not accessible")?
    };
    let newline = data
        .iter()
        .position(|b| *b == b'\n')
        .context("invalid attachment header")?;
    Ok(context::image_part(
        std::str::from_utf8(&data[..newline])?,
        &data[newline + 1..],
    )?)
}
pub fn remove(home: &Path, owner: &str, id: &str) -> Result<()> {
    if crate::database::shared() {
        if crate::database::cluster()?.execute(
            "DELETE FROM shared_attachments WHERE owner=? AND id=?",
            [owner, id],
        )? != 1
        {
            bail!("attachment not accessible")
        }
        return Ok(());
    }
    fs::remove_file(location(home, owner, id)?).context("attachment not accessible")
}
/// One bad attachment must not kill the Session: missing files, corrupt
/// headers and raw image parts become text placeholders instead of failing
/// every later model call of this conversation.
pub fn resolve(home: &Path, owner: &str, messages: &mut [Value]) {
    for message in messages {
        let mut source_attachments = serde_json::Map::new();
        if let Some(parts) = message["content"].as_array_mut() {
            for (index, part) in parts.iter_mut().enumerate() {
                if part["type"] == "attachment" {
                    let id = part["attachment_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    source_attachments.insert(index.to_string(), json!(id));
                    *part = match read(home, owner, &id) {
                        Ok(image) => image,
                        Err(_) => {
                            json!({"type":"text","text":format!("[attachment unavailable: {id}]")})
                        }
                    };
                } else if part["type"] == "image_url" {
                    // Raw image parts never reached a provider; degrading them
                    // keeps the conversation usable instead of poisoning it.
                    let url = part["image_url"]["url"].as_str().unwrap_or_default();
                    *part = json!({"type":"text","text":format!(
                        "[image not shown to this model: {}]",
                        crate::context::image_evidence(url)
                    )});
                }
            }
        }
        if !source_attachments.is_empty() {
            message["source_attachments"] = Value::Object(source_attachments);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nbody";

    fn stored(home: &Path, owner: &str, id: &str) {
        let path = home
            .join("artifacts")
            .join("images")
            .join(format!("{:x}", Sha256::digest(owner)))
            .join(id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut data = b"image/png\n".to_vec();
        data.extend_from_slice(PNG);
        fs::write(path, data).unwrap();
    }

    #[test]
    fn a_readable_attachment_becomes_a_native_image_part() {
        let home = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4().to_string();
        stored(home.path(), "owner", &id);
        let mut messages = vec![json!({"role":"user","content":[
            {"type":"text","text":"see"},
            {"type":"attachment","attachment_id":id},
        ]})];
        resolve(home.path(), "owner", &mut messages);
        let part = &messages[0]["content"][1];
        assert_eq!(part["type"], "image_url");
        assert_eq!(
            part["image_url"]["url"].as_str().unwrap(),
            format!("data:image/png;base64,{}", STANDARD.encode(PNG))
        );
        assert_eq!(messages[0]["source_attachments"]["1"], json!(id));
    }

    #[test]
    fn a_missing_attachment_and_a_raw_image_part_degrade_without_failing() {
        let home = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4().to_string();
        let mut messages = vec![json!({"role":"user","content":[
            {"type":"attachment","attachment_id":id},
            {"type":"image_url","image_url":{"url":"data:image/png;base64,AAAA"}},
            {"type":"image_url","image_url":{"url":"https://example.com/pic.png"}},
        ]})];
        resolve(home.path(), "owner", &mut messages);
        let parts = messages[0]["content"].as_array().unwrap();
        assert_eq!(parts[0]["type"], "text");
        assert!(parts[0]["text"].as_str().unwrap().contains("unavailable"));
        assert_eq!(parts[1]["type"], "text");
        assert!(parts[1]["text"].as_str().unwrap().contains("image/png"));
        assert_eq!(
            parts[2]["text"].as_str().unwrap(),
            "[image not shown to this model: https://example.com/pic.png]"
        );
        assert!(
            parts
                .iter()
                .all(|part| part["type"] != "image_url" && part["type"] != "attachment")
        );
    }
}
