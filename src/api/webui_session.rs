//! Remember a browser without persisting its original API credential.
use super::*;
use axum::http::header;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const COOKIE: &str = "__Host-loom-webui";
const TTL: i64 = 30 * 24 * 60 * 60;

// A plain browser navigation or form submission must never authenticate with the cookie.
fn marker(headers: &HeaderMap) -> Option<&str> {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|site| site != "same-origin")
    {
        return None;
    }
    headers.get("x-loom-webui")?.to_str().ok()
}

fn cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, value)| {
            *name == COOKIE && value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
        })
        .map(|(_, value)| value)
}

fn session_id(secret: &str) -> String {
    format!("{:x}", Sha256::digest(secret))
}

// The cookie secret is never written to SQLite. Removing or changing the configured
// credential (including its privileges) invalidates all of its remembered browsers.
fn binding(secret: &str, token: &str, who: &Identity) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(secret);
    hash.update(serde_json::to_vec(who).expect("serializable identity"));
    hash.update(token);
    hash.finalize().into()
}

fn resolve<'a>(app: &'a App, secret: &str, id: &str) -> Result<Option<&'a Identity>, ApiError> {
    let Some(saved) = app.db.webui_binding(id)? else {
        return Ok(None);
    };
    let identity =
        app.cfg.tokens.iter().find_map(|(token, who)| {
            (binding(secret, token, who).as_slice() == saved).then_some(who)
        });
    if identity.is_none() && !crate::database::shared() {
        app.db.revoke_webui_login(id)?;
    }
    Ok(identity)
}

pub(super) fn authenticate<'a>(
    app: &'a App,
    headers: &HeaderMap,
) -> Result<Option<&'a Identity>, ApiError> {
    let (Some(id), Some(secret)) = (marker(headers), cookie(headers)) else {
        return Ok(None);
    };
    // An old tab must not submit a draft under a different tab's new account.
    if id != session_id(secret) {
        return Ok(None);
    }
    resolve(app, secret, id)
}

pub(super) fn handle(app: &App, headers: &HeaderMap, method: Method) -> Result<Response, ApiError> {
    let marker = marker(headers).ok_or_else(deny)?;
    if method != Method::DELETE
        && app
            .catalog
            .webui_asset("index.html")
            .map_err(catalog_err)?
            .is_none()
    {
        return Err(ApiError(StatusCode::NOT_FOUND, "WebUI disabled".into()));
    }
    let current = cookie(headers);
    let previous = current.map(session_id);
    let (session, set_cookie) = match method {
        Method::GET if marker == "restore" => {
            let mut found = None;
            if let (Some(secret), Some(id)) = (current, previous)
                && resolve(app, secret, &id)?.is_some()
            {
                found = Some(id);
            }
            (found, None)
        }
        Method::POST if marker == "connect" => {
            let (token, who) = bearer(app, headers)
                .ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, "invalid bearer".into()))?;
            let secret = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
            let id = session_id(&secret);
            app.db.save_webui_login(
                previous.as_deref(),
                &id,
                &binding(&secret, token, who),
                TTL,
            )?;
            (Some(id), Some((secret, TTL)))
        }
        Method::DELETE => {
            if let Some(id) = previous {
                if marker != id {
                    return Err(deny());
                }
                app.db.revoke_webui_login(&id)?;
            }
            (None, Some((String::new(), 0)))
        }
        _ => return Err(deny()),
    };
    let mut response = Json(json!({"session":session})).into_response();
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    if let Some((secret, age)) = set_cookie {
        h.insert(
            header::SET_COOKIE,
            format!("{COOKIE}={secret}; Max-Age={age}; Path=/; HttpOnly; Secure; SameSite=Strict")
                .parse()
                .unwrap(),
        );
    }
    Ok(response)
}
