use super::*;

use super::super::discovery::REFRESH_SCOPES as SCOPES;

fn scopes(call: &Value) -> Result<Vec<&str>> {
    let args = call["arguments"]
        .as_object()
        .context("expected a refresh object")?;
    if args.keys().any(|k| k != "scopes") {
        bail!("refresh_context accepts only scopes; it cannot grant or select tools")
    }
    let Some(requested) = args.get("scopes") else {
        return Ok(SCOPES.to_vec());
    };
    let entries = requested
        .as_array()
        .filter(|a| !a.is_empty())
        .context("expected a nonempty scopes array")?;
    let mut result = vec![];
    for item in entries {
        let scope = item
            .as_str()
            .filter(|s| SCOPES.contains(s))
            .context("unknown refresh scope")?;
        if result.contains(&scope) {
            bail!("duplicate refresh scope")
        }
        result.push(scope);
    }
    Ok(result)
}

pub(super) async fn execute(app: &App, work: &Work, call: &Value) -> Result<Value> {
    let result = async {
        let scopes = scopes(call)?;
        let run = &work.run;
        let owner = s(run, "owner")?;
        let sid = s(run, "session_id")?;
        let session = app.db.get(owner, "session", sid)?;
        let (selection, mut receipt) = if scopes.contains(&"tools") {
            app.catalog
                .sync_selected_oi(&session)
                .await
                .map_err(anyhow::Error::msg)?;
            let (selection, receipt) = app
                .catalog
                .reselect_oi(run, &session, &objects(&call["directory"]))
                .map_err(anyhow::Error::msg)?;
            (Some(selection), receipt)
        } else {
            (None, json!({}))
        };
        receipt["scopes"] = json!(scopes);
        if scopes.contains(&"skills") {
            let skills = skill_refresh::execute(
                app,
                work,
                call,
                &session,
                selection.as_ref().unwrap_or(run),
            )
            .await?;
            if skills.get("waiting_for").is_some() {
                return Ok(skills);
            }
            receipt["skills"] = skills;
        }
        let saved = app.db.commit_context_refresh(
            work,
            s(call, "id")?,
            &session,
            selection.as_ref(),
            receipt,
        )?;
        Ok(result_of(&saved))
    }
    .await;
    match result {
        Ok(value) => Ok(value),
        Err(error) => settle(app, work, call, Err(error)),
    }
}
