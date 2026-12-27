use crate::config::{replace_file, Store};
use crate::model::{AppConfig, MonitorStatus};
use chrono::{Local, TimeDelta};
use std::collections::HashMap;
use std::path::Path;

pub const CACHE: &str = "cache.json";
pub const STATE: &str = "state.json";
pub type StatusMap = HashMap<String, MonitorStatus>;

async fn read(file: &str) -> Option<Vec<MonitorStatus>> {
    match tokio::fs::read(file).await {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(items) => return Some(items),
            Err(e) => tracing::warn!("Ignoring invalid {file}: {e}"),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => tracing::warn!("Cannot read {file}: {e}"),
    }
    None
}

pub async fn restore(store: &Store) -> StatusMap {
    let saved = read(STATE).await;
    let cache = read(CACHE).await.unwrap_or_default();
    let legacy = if saved.is_none() {
        store.legacy_states()
    } else {
        HashMap::new()
    };
    restore_items(&store.current, cache, legacy, saved)
}

fn restore_items(
    config: &AppConfig,
    cache: Vec<MonitorStatus>,
    legacy: HashMap<String, bool>,
    saved: Option<Vec<MonitorStatus>>,
) -> StatusMap {
    let mut records: StatusMap = cache
        .into_iter()
        .map(|s| (s.target.id.clone(), s))
        .collect();
    let mut states: Option<StatusMap> = saved.map(|items| {
        items
            .into_iter()
            .map(|s| (s.target.id.clone(), s))
            .collect()
    });
    let cutoff = Local::now() - TimeDelta::days(config.data_retention_days as i64);
    config
        .targets
        .iter()
        .map(|target| {
            let mut status = records.remove(&target.id).unwrap_or_else(|| {
                let mut fresh = MonitorStatus::new(target.clone());
                fresh.runtime.current_state = legacy.get(&target.id).copied();
                fresh
            });
            status.reconfigure(target, cutoff);
            // 新版状态快照优先于上次正常关机时的缓存。老版本只有缓存。
            if let Some(saved) = &mut states {
                match saved.remove(&target.id) {
                    Some(mut s) if s.target.same_endpoint(target) => {
                        s.reconfigure(target, cutoff);
                        status.runtime = s.runtime;
                    }
                    _ => status = MonitorStatus::new(target.clone()),
                }
            }
            (target.id.clone(), status)
        })
        .collect()
}

pub async fn save_state(statuses: &StatusMap) -> anyhow::Result<()> {
    let items: Vec<_> = statuses
        .values()
        .map(|s| MonitorStatus {
            target: s.target.clone(),
            runtime: s.runtime,
            records: Default::default(),
        })
        .collect();
    replace_file(Path::new(STATE), &serde_json::to_vec(&items)?).await
}

pub fn save_cache(statuses: &StatusMap) -> anyhow::Result<()> {
    use std::io::Write;
    let path = Path::new(CACHE);
    let tmp = path.with_extension("json.tmp");
    let mut writer = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
    serde_json::to_writer(&mut writer, &statuses.values().collect::<Vec<_>>())?;
    writer.flush()?;
    drop(writer);
    std::fs::rename(tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::target;
    #[test]
    fn legacy_history_and_newer_state_are_merged_by_endpoint() {
        let old = || {
            serde_json::from_value(serde_json::json!({
                "target":target(),"current_state":false,
                "records":[{"timestamp":Local::now(),"success":false}]
            }))
            .unwrap()
        };
        let mut config = AppConfig {
            targets: vec![target()],
            alert: Default::default(),
            data_retention_days: 1,
        };
        let migrated = restore_items(
            &config,
            vec![],
            HashMap::from([("test".to_owned(), true)]),
            None,
        );
        assert_eq!(migrated["test"].runtime.current_state, Some(true));
        let legacy = restore_items(
            &config,
            vec![old()],
            HashMap::from([("test".to_owned(), true)]),
            None,
        );
        assert_eq!(legacy["test"].runtime.current_state, Some(false));
        assert!(!legacy["test"].records[0].changed);
        let mut state = MonitorStatus::new(target());
        state.runtime.current_state = Some(true);
        state.runtime.pending = 2;
        let restored = restore_items(&config, vec![old()], HashMap::new(), Some(vec![state]));
        assert_eq!(restored["test"].runtime.current_state, Some(true));
        assert_eq!(restored["test"].runtime.pending, 2);
        assert_eq!(restored["test"].records.len(), 1);
        config.targets[0].host = "localhost".into();
        let replaced = restore_items(
            &config,
            vec![old()],
            HashMap::from([("test".to_owned(), true)]),
            None,
        );
        assert!(replaced["test"].records.is_empty());
        assert_eq!(replaced["test"].runtime.current_state, None);
    }
}
