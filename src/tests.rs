use crate::model::{AppConfig, MonitorStatus, ProbeRecord, Target};
use chrono::{Local, TimeDelta};

pub fn target() -> Target {
    serde_json::from_str(
        r#"{"id":"test","name":"Test","host":"127.0.0.1","port":80,"last_known_state":true}"#,
    )
    .unwrap()
}

pub fn sample(success: bool, age: i64) -> ProbeRecord {
    ProbeRecord {
        timestamp: Local::now() - TimeDelta::seconds(age),
        success,
        latency_ms: success.then_some(5.0),
        message: None,
        changed: false,
    }
}

fn status() -> MonitorStatus {
    MonitorStatus::new(target())
}

#[test]
fn startup_is_silent_and_both_directions_require_a_streak() {
    let mut s = status();
    let cutoff = Local::now() - TimeDelta::days(1);
    for (success, changed, state) in [
        (true, false, true),
        (false, false, true),
        (true, false, true),
        (false, false, true),
        (false, false, true),
        (false, true, false),
        (true, false, false),
        (false, false, false),
        (true, false, false),
        (true, false, false),
        (true, true, true),
    ] {
        assert_eq!(s.record(sample(success, 0), cutoff).changed, changed);
        assert_eq!(s.runtime.current_state, Some(state));
    }
    let view = s.view(cutoff);
    assert_eq!(view.events.len(), 2);
    assert!(view.events[0].success);
}

#[test]
fn threshold_one_still_has_silent_initialization() {
    let mut s = status();
    s.target.threshold = 1;
    let cutoff = Local::now() - TimeDelta::days(1);
    assert!(!s.record(sample(false, 0), cutoff).changed);
    assert!(s.record(sample(true, 0), cutoff).changed);
}

#[test]
fn prune_all_expired_and_query_by_timestamp() {
    let mut s = status();
    let now = Local::now();
    for age in [172800, 90000, 1800, 5] {
        s.record(sample(age == 5, age), now - TimeDelta::days(3));
    }
    s.reconfigure(&target(), now - TimeDelta::days(1));
    assert_eq!(s.records.len(), 2);
    let window = s.view(now - TimeDelta::minutes(10));
    assert_eq!(window.records.len(), 1);
    assert!(window.records[0].1);
}

#[test]
fn reconfiguration_preserves_only_matching_endpoints() {
    let cutoff = Local::now() - TimeDelta::days(1);
    let mut s = status();
    s.record(sample(true, 1), cutoff);
    s.record(sample(false, 0), cutoff);
    let mut t = target();
    t.name = "Renamed".into();
    s.reconfigure(&t, cutoff);
    assert_eq!(s.runtime.pending, 1);
    t.threshold = 2;
    s.reconfigure(&t, cutoff);
    assert_eq!(s.runtime.pending, 0);
    assert_eq!(s.records.len(), 2);
    t.port = Some(8080);
    s.reconfigure(&t, cutoff);
    assert_eq!(s.runtime.current_state, None);
    assert!(s.records.is_empty());
}

#[tokio::test]
async fn disk_edits_survive_stale_forms_and_invalid_reload() {
    let path = std::env::temp_dir().join(format!("netwatch-{}.json", uuid::Uuid::new_v4()));
    let mut store = crate::config::Store::open(path.clone()).await.unwrap();
    let revision = store.revision.clone();
    let old = store.current.clone();
    let changed = AppConfig {
        targets: vec![target()],
        ..old.clone()
    };
    let text = serde_json::to_string(&changed).unwrap();
    assert!(!text.contains("last_known_state"));
    std::fs::write(&path, "{").unwrap();
    assert!(store.reload().await.is_err());
    assert_eq!(store.revision, revision);
    std::fs::write(&path, &text).unwrap();
    assert!(store.save(old.clone(), Some(&revision)).await.is_err());
    assert!(store.reload().await.unwrap());
    assert!(store.save(old, Some(&revision)).await.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    let mut invalid = changed.clone();
    invalid.targets.push(target());
    assert!(store.save(invalid, None).await.is_err());
    let current = store.revision.clone();
    store.save(changed, Some(&current)).await.unwrap();
    assert!(!store.reload().await.unwrap());
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn legacy_state_is_read_only_during_upgrade() {
    let path = std::env::temp_dir().join(format!("netwatch-{}.json", uuid::Uuid::new_v4()));
    let text = r#"{"targets":[{"id":"old","host":"localhost","name":"old","last_known_state":true}],"alert":{"enabled":false}}"#;
    std::fs::write(&path, text).unwrap();
    let mut store = crate::config::Store::open(path.clone()).await.unwrap();
    assert_eq!(store.legacy_states().get("old"), Some(&true));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    store.save(store.current.clone(), None).await.unwrap();
    assert!(!std::fs::read_to_string(&path)
        .unwrap()
        .contains("last_known_state"));
    std::fs::remove_file(path).unwrap();
}
