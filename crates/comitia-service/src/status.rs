//! An administrator can test admission to a writer transaction. The row
//! insert is always rolled back and cannot attest to future commit durability.
use super::*;
use std::time::Instant;

#[derive(Default, serde::Serialize)]
pub(crate) struct Writes {
    write_attempts: u64,
    write_failures: u64,
    last_write_duration_ms: u64,
    max_write_duration_ms: u64,
    last_write_failure_duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_write_error_class: Option<&'static str>,
}

impl Writes {
    pub fn record(&mut self, elapsed: u64, result: Result<()>, probe: bool, timed_out: bool) {
        self.write_attempts += 1;
        self.last_write_duration_ms = elapsed;
        self.max_write_duration_ms = self.max_write_duration_ms.max(elapsed);
        if matches!(result, Err(Error::Internal)) {
            self.write_failures += 1;
            self.last_write_failure_duration_ms = elapsed;
            self.last_write_error_class = Some(if timed_out {
                "deadline_exceeded"
            } else {
                "internal"
            });
        } else if result.is_ok() && !probe {
            self.last_write_error_class = None;
        }
    }
}

impl Service {
    async fn probe(&self, raw: &str) -> Result<()> {
        let mut db = self.0.begin(true).await?;
        // Reauthorize under the writer lock. The initial read only gates
        // disclosure of a timeout and cannot confer write access.
        let a = self.native_actor(&mut db, raw).await?;
        if !a.admin {
            return Err(Error::Forbidden);
        }
        db.exec("INSERT INTO principals(id,name,admin,created_at) VALUES($1,'storage-probe',FALSE,ts($2))",
            &[&id(),&timestamp(db.now)]).await?;
        // SQLx rolls the transaction back on drop, including timeout paths.
        Ok(())
    }

    pub(super) async fn storage_status(&self, raw: &str) -> Result<Value> {
        let start = Instant::now();
        let probe = tokio::time::timeout(Duration::from_millis(250), self.probe(raw)).await;
        let elapsed = start.elapsed().as_millis() as u64;
        let timed_out = probe.is_err();
        let result = probe.unwrap_or(Err(Error::Internal));
        let mut stats = self.2.lock().map_err(|_| Error::Internal)?;
        stats.record(elapsed, result, true, timed_out);
        if let Err(e) = result
            && e != Error::Internal
        {
            return Err(e);
        }
        let mut info = json!(*stats);
        info["write_ready"] = json!(result.is_ok());
        info["probe_duration_ms"] = json!(elapsed);
        Ok(json!({"storage_status":info}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use comitia_config::{Config, Database};

    #[tokio::test]
    async fn probe_rolls_back_and_reports_writer_contention() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(
            &Config {
                production: false,
                database: Database::Sqlite {
                    path: dir.path().join("store.db"),
                },
            },
            true,
        )
        .await
        .unwrap();
        let service = Service::new(db);
        let owner = service.bootstrap("owner", 3600).await.unwrap();
        let token = owner["credential"]["Token"].as_str().unwrap();
        let check = || service.call(token, "storage_status", json!({}));
        let initial = check().await.unwrap();
        assert_eq!(initial["storage_status"]["write_ready"], true);
        let mut writer = service.0.begin(true).await.unwrap();
        assert_eq!(
            writer
                .one("SELECT count(*) FROM principals", &[])
                .await
                .unwrap()
                .unwrap()
                .num(0)
                .unwrap(),
            1
        );
        let stalled = check().await.unwrap();
        assert_eq!(stalled["storage_status"]["write_ready"], false);
        assert_eq!(
            stalled["storage_status"]["last_write_error_class"],
            "deadline_exceeded"
        );
        drop(writer);
        let recovered = check().await.unwrap();
        assert_eq!(recovered["storage_status"]["write_ready"], true);
        assert_eq!(recovered["storage_status"]["write_failures"], 1);
        assert_eq!(recovered["storage_status"]["write_attempts"], 3);
        service
            .call(token, "workspaces/create", json!({"name":"workspace"}))
            .await
            .unwrap();
        assert!(
            check().await.unwrap()["storage_status"]
                .get("last_write_error_class")
                .is_none()
        );
    }
}
