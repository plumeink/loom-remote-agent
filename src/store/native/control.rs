//! Recovery never creates a replacement invocation. Cancellation is a request,
//! not evidence about the outcome of the original device action.
use super::*;

impl Store {
    pub(super) fn reconcile_native(&self, peer: &Endpoint, stream: &str) -> Result<()> {
        let ready = self.read(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM oi_active WHERE peer=? AND next_check<=?)",
                params![stream, now(c)?],
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        if !ready {
            return Ok(());
        }
        self.tx(|c|{
            let t=now(c)?;
            let pending = c.prepare("SELECT request_id,cancellation FROM oi_active WHERE peer=? AND next_check<=? ORDER BY next_check LIMIT 16")?
                .query_map(params![stream,t], |r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?
                .collect::<loom_core::db::Result<Vec<_>>>()?;
            for (id,stop) in pending{
                let Some((original,receipt))=peer.existing(c,&self.journal,&id).map_err(map_err)? else{
                    return Err(StoreError::Storage("missing command for active invocation".into()))
                };
                if receipt.as_ref().is_some_and(Envelope::final_status){
                    c.execute("DELETE FROM oi_active WHERE request_id=?",[id])?;
                    continue
                }
                let control = loom_oic_sdk::native::control(
                    &peer.wire().map_err(map_err)?, &id, stop == 1
                ).map_err(map_err)?;
                self.journal.register(c,&control,"").map_err(map_err)?;
                self.journal.enqueue(c,&control).map_err(map_err)?;
                if original.expired() && !receipt.as_ref().is_some_and(|r|r["status"]=="unknown"){
                    // A timeout is not a terminal receipt. A later authenticated
                    // outcome can still resolve this call, even on another pod.
                    let owner:String=c.query_row("SELECT owner FROM objects WHERE kind='tool_call' AND id=?",[&id],|r|r.get(0))?;
                    let mut call=load(c,&owner,"tool_call",&id)?;
                    if !matches!(call["status"].as_str(),Some("completed"|"cancelled"|"failed"|"unknown")){
                        call["status"]=json!("unknown");
                        call["recovery_status"]=json!("awaiting_verification");
                        save(c,"tool_call",&call)?;
                    }
                }
                c.execute("UPDATE oi_active SET next_check=?,cancellation=? WHERE request_id=?",params![t+if stop==1{60}else{300},if stop==1{2}else{stop},id])?;
            }
            Ok(())
        })
    }
}
