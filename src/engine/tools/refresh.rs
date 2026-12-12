use super::*;

pub(super) async fn execute(app: &App, work: &Work, call: &Value) -> Result<Value> {
    let result = async {
        if call["arguments"] != json!({}) {
            bail!("refresh_tools takes an empty object; it cannot grant or select tools")
        }
        let run = &work.run;
        let owner = s(run, "owner")?;
        let sid = s(run, "session_id")?;
        let session = app.db.get(owner, "session", sid)?;
        app.catalog
            .sync_selected_oi(&session)
            .await
            .map_err(anyhow::Error::msg)?;
        let (selection, receipt) = app
            .catalog
            .reselect_oi(run, &session, &objects(&call["directory"]))
            .map_err(anyhow::Error::msg)?;
        let saved =
            app.db
                .commit_tool_refresh(work, s(call, "id")?, &session, &selection, receipt)?;
        Ok(result_of(&saved))
    }
    .await;
    match result {
        Ok(value) => Ok(value),
        Err(error) => settle(app, work, call, Err(error)),
    }
}
