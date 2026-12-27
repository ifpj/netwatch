use crate::alert::Alert;
use crate::config::Store;
use crate::history::{self, StatusMap};
use crate::model::{AppConfig, MonitorStatus, ProbeRecord, Protocol, Snapshot, Target, Update};
use chrono::{Local, TimeDelta};
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, oneshot, watch, Semaphore};
use tokio::task::JoinHandle;
use tokio::time::{interval, Duration, Instant, MissedTickBehavior};
use trust_dns_resolver::TokioAsyncResolver;

#[async_trait::async_trait]
trait Probe {
    async fn probe(&self, target: &Target) -> (bool, Option<f32>, Option<String>);
}

struct TcpProbe;
#[async_trait::async_trait]
impl Probe for TcpProbe {
    async fn probe(&self, target: &Target) -> (bool, Option<f32>, Option<String>) {
        let port = target.port.unwrap_or(80);
        let addr = format!("{}:{}", target.host, port);
        let start = Instant::now();

        match tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(&addr)).await {
            Ok(Ok(_)) => (
                true,
                Some(start.elapsed().as_micros() as f32 / 1000.0),
                None,
            ),
            Ok(Err(e)) => (false, None, Some(e.to_string())),
            Err(_) => (false, None, Some("Timeout".to_string())),
        }
    }
}

struct IcmpProbe;
#[async_trait::async_trait]
impl Probe for IcmpProbe {
    async fn probe(&self, target: &Target) -> (bool, Option<f32>, Option<String>) {
        // ICMP requires raw socket, might fail without root.
        // surge-ping 0.8 usage:
        // Pinger::new(_host)?.ping(seq, identifier, payload)

        // 解析 IP
        let ip = match target.host.parse::<IpAddr>() {
            Ok(ip) => ip,
            Err(_) => {
                // 尝试解析域名
                match TokioAsyncResolver::tokio_from_system_conf() {
                    Ok(resolver) => match resolver.lookup_ip(target.host.as_str()).await {
                        Ok(ips) => {
                            if let Some(ip) = ips.iter().next() {
                                ip
                            } else {
                                return (false, None, Some("DNS resolution failed".into()));
                            }
                        }
                        Err(e) => return (false, None, Some(format!("DNS error: {}", e))),
                    },
                    Err(_) => return (false, None, Some("Resolver init failed".into())),
                }
            }
        };

        let payload = [0; 8];
        match surge_ping::ping(ip, &payload).await {
            Ok((_, duration)) => (true, Some(duration.as_micros() as f32 / 1000.0), None),
            Err(e) => (false, None, Some(e.to_string())),
        }
    }
}

use once_cell::sync::Lazy;
use std::net::SocketAddr;
use trust_dns_resolver::config::{
    NameServerConfig, Protocol as DnsProtocol, ResolverConfig, ResolverOpts,
};

static HTTP_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .danger_accept_invalid_certs(true) // Allow self-signed certs for monitoring flexibility
        .no_gzip() // We only care about headers/status mostly
        .pool_max_idle_per_host(0) // Disable connection pooling to prevent stale connection timeouts
        .user_agent(concat!("NetWatch/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("Failed to build HTTP client")
});

struct HttpProbe;
#[async_trait::async_trait]
impl Probe for HttpProbe {
    async fn probe(&self, target: &Target) -> (bool, Option<f32>, Option<String>) {
        let protocol = match target.protocol {
            Protocol::Https => "https",
            _ => "http",
        };

        let host = if target.host.contains("://") {
            target.host.clone()
        } else {
            let port_str = target.port.map(|p| format!(":{}", p)).unwrap_or_default();
            format!("{}://{}{}", protocol, target.host, port_str)
        };

        let start = Instant::now();
        match HTTP_CLIENT.get(&host).send().await {
            Ok(res) => {
                let duration = start.elapsed().as_micros() as f32 / 1000.0;
                let status = res.status();
                if status.is_success() {
                    (true, Some(duration), Some(format!("Status: {}", status)))
                } else {
                    (false, None, Some(format!("HTTP Error: {}", status)))
                }
            }
            Err(e) => (false, None, Some(e.to_string())),
        }
    }
}

struct HeadProbe;
#[async_trait::async_trait]
impl Probe for HeadProbe {
    async fn probe(&self, target: &Target) -> (bool, Option<f32>, Option<String>) {
        let protocol = match target.protocol {
            Protocol::HttpsHead => "https",
            _ => "http",
        };

        let host = if target.host.contains("://") {
            target.host.clone()
        } else {
            let port_str = target.port.map(|p| format!(":{}", p)).unwrap_or_default();
            format!("{}://{}{}", protocol, target.host, port_str)
        };

        let start = Instant::now();
        match HTTP_CLIENT.head(&host).send().await {
            Ok(res) => {
                let duration = start.elapsed().as_micros() as f32 / 1000.0;
                let status = res.status();
                if status.is_success() {
                    (true, Some(duration), Some(format!("Status: {}", status)))
                } else {
                    (false, None, Some(format!("HTTP Error: {}", status)))
                }
            }
            Err(e) => (false, None, Some(e.to_string())),
        }
    }
}

struct DnsProbe;
#[async_trait::async_trait]
impl Probe for DnsProbe {
    async fn probe(&self, target: &Target) -> (bool, Option<f32>, Option<String>) {
        // Parse target host as IP for custom Name Server
        let ip = match target.host.parse::<IpAddr>() {
            Ok(ip) => ip,
            Err(e) => return (false, None, Some(format!("Invalid DNS Server IP: {}", e))),
        };

        let port = target.port.unwrap_or(53);
        let socket_addr = SocketAddr::new(ip, port);

        // Configure resolver to use the target as Name Server
        let mut config = ResolverConfig::new();
        config.add_name_server(NameServerConfig::new(socket_addr, DnsProtocol::Udp));

        // Create resolver
        let resolver = TokioAsyncResolver::tokio(config, ResolverOpts::default());

        // Query a stable domain (e.g., www.baidu.com)
        let query_domain = "www.baidu.com";
        let start = Instant::now();

        match tokio::time::timeout(Duration::from_secs(3), resolver.lookup_ip(query_domain)).await {
            Ok(Ok(ips)) => {
                let duration = start.elapsed().as_micros() as f32 / 1000.0;
                let result = ips
                    .iter()
                    .map(|ip| ip.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                (true, Some(duration), Some(result))
            }
            Ok(Err(e)) => (false, None, Some(e.to_string())),
            Err(_) => (false, None, Some("Timeout".to_string())),
        }
    }
}

pub type Subscription = (Snapshot, broadcast::Receiver<Option<String>>);

pub enum Command {
    Get(oneshot::Sender<(String, AppConfig)>),
    Save {
        config: AppConfig,
        expected: Option<String>,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    Subscribe {
        seconds: Option<u64>,
        reply: oneshot::Sender<Subscription>,
    },
}

struct Sample {
    id: String,
    worker: tokio::task::Id,
    record: ProbeRecord,
}

async fn probe_loop(target: Target, tx: mpsc::Sender<Sample>, permits: Arc<Semaphore>) {
    let probe: Box<dyn Probe + Send + Sync> = match target.protocol {
        Protocol::Tcp => Box::new(TcpProbe),
        Protocol::Icmp => Box::new(IcmpProbe),
        Protocol::Dns => Box::new(DnsProbe),
        Protocol::Http | Protocol::Https => Box::new(HttpProbe),
        Protocol::HttpHead | Protocol::HttpsHead => Box::new(HeadProbe),
    };
    let mut ticks = interval(Duration::from_secs(10));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        ticks.tick().await;
        let (success, latency_ms, message) = {
            let _permit = permits.acquire().await.expect("probe semaphore");
            tokio::time::timeout(Duration::from_secs(10), probe.probe(&target))
                .await
                .unwrap_or_else(|_| (false, None, Some("Timeout".into())))
        };
        let record = ProbeRecord {
            timestamp: Local::now(),
            latency_ms,
            success,
            message,
            changed: false,
        };
        if tx
            .send(Sample {
                id: target.id.clone(),
                worker: tokio::task::id(),
                record,
            })
            .await
            .is_err()
        {
            return;
        }
    }
}

struct Engine {
    store: Store,
    statuses: StatusMap,
    workers: HashMap<String, JoinHandle<()>>,
    permits: Arc<Semaphore>,
    samples: mpsc::Sender<Sample>,
    alerts: mpsc::Sender<Alert>,
    updates: broadcast::Sender<Option<String>>,
    dirty: bool,
}

impl Engine {
    fn reconcile(&mut self) {
        let config = &self.store.current;
        let ids: HashSet<_> = config.targets.iter().map(|t| &t.id).collect();
        self.statuses.retain(|id, _| ids.contains(id));
        self.workers.retain(|id, worker| {
            if ids.contains(id) {
                return true;
            }
            worker.abort();
            false
        });
        let cutoff = Local::now() - TimeDelta::days(config.data_retention_days as i64);
        for target in &config.targets {
            let status = self
                .statuses
                .entry(target.id.clone())
                .or_insert_with(|| MonitorStatus::new(target.clone()));
            if !status.target.same_endpoint(target) {
                if let Some(worker) = self.workers.remove(&target.id) {
                    worker.abort();
                }
            }
            status.reconfigure(target, cutoff);
            self.workers.entry(target.id.clone()).or_insert_with(|| {
                tokio::spawn(probe_loop(
                    target.clone(),
                    self.samples.clone(),
                    self.permits.clone(),
                ))
            });
        }
        self.dirty = true;
        // 通知所有订阅者重取快照，包含删除、排序和保留期变更。
        let _ = self.updates.send(None);
    }

    fn observe(&mut self, sample: Sample) {
        // 任务取消时，队列内可能还有同 ID 的旧探测结果。
        if self.workers.get(&sample.id).map(JoinHandle::id) != Some(sample.worker) {
            return;
        }
        let status = self.statuses.get_mut(&sample.id).expect("active target");
        let config = &self.store.current;
        let before = status.runtime;
        let cutoff = sample.record.timestamp - TimeDelta::days(config.data_retention_days as i64);
        let record = status.record(sample.record, cutoff).clone();
        self.dirty |= before != status.runtime;
        if record.changed {
            tracing::info!(
                "Confirmed state for {}: {}",
                status.target.name,
                record.success
            );
            if config.alert.enabled && config.alert.webhooks.iter().any(|w| w.enabled) {
                let alert = Alert {
                    target: status.target.clone(),
                    record: record.clone(),
                    config: config.alert.clone(),
                };
                if let Err(e) = self.alerts.try_send(alert) {
                    tracing::error!("Alert for {} could not be queued: {e}", sample.id);
                }
            }
        }
        if self.updates.receiver_count() > 0 {
            let update = Update {
                id: &sample.id,
                current_state: status.runtime.current_state,
                record: &record,
            };
            let _ = self.updates.send(Some(
                serde_json::to_string(&update).expect("serialize update"),
            ));
        }
    }

    fn subscribe(&self, seconds: Option<u64>) -> Subscription {
        let config = &self.store.current;
        let now = Local::now();
        let max = config.data_retention_days * 86_400;
        let cutoff = now - TimeDelta::seconds(seconds.unwrap_or(max).clamp(1, max) as i64);
        let targets = config
            .targets
            .iter()
            .map(|t| self.statuses[&t.id].view(cutoff))
            .collect();
        // 在同一轮处理快照与订阅，不会漏掉或重复应用增量。
        (
            Snapshot {
                targets,
                data_retention_days: config.data_retention_days,
                now: now.timestamp_millis(),
            },
            self.updates.subscribe(),
        )
    }

    async fn command(&mut self, cmd: Command) {
        match cmd {
            Command::Get(reply) => {
                let _ = reply.send((self.store.revision.clone(), self.store.current.clone()));
            }
            Command::Subscribe { seconds, reply } => {
                let _ = reply.send(self.subscribe(seconds));
            }
            Command::Save {
                config,
                expected,
                reply,
            } => {
                let result = self.store.save(config, expected.as_deref()).await;
                if result.is_ok() {
                    self.reconcile();
                }
                let _ = reply.send(result);
            }
        }
    }

    async fn flush(&mut self) {
        if self.dirty {
            match history::save_state(&self.statuses).await {
                Ok(()) => self.dirty = false,
                Err(e) => tracing::error!("Cannot save state: {e}"),
            }
        }
    }
}

pub async fn run(
    store: Store,
    mut commands: mpsc::Receiver<Command>,
    alerts: mpsc::Sender<Alert>,
    mut stop: watch::Receiver<bool>,
) {
    let (samples, mut rx) = mpsc::channel(256);
    let statuses = history::restore(&store).await;
    let mut engine = Engine {
        store,
        statuses,
        workers: HashMap::new(),
        permits: Arc::new(Semaphore::new(64)),
        samples,
        alerts,
        updates: broadcast::channel(1024).0,
        dirty: false,
    };
    engine.reconcile();
    let mut tick = interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    while !*stop.borrow() {
        tokio::select! {
            _ = stop.changed() => break,
            cmd = commands.recv() => match cmd {
                Some(cmd) => engine.command(cmd).await,
                None => break,
            },
            Some(sample) = rx.recv() => engine.observe(sample),
            _ = tick.tick() => {
                match engine.store.reload().await {
                    Ok(true) => engine.reconcile(),
                    Err(e) => tracing::warn!("Keeping last valid configuration: {e}"),
                    Ok(false) => {}
                }
                engine.flush().await;
            }
        }
    }
    for worker in engine.workers.values() {
        worker.abort();
    }
    rx.close();
    while let Some(sample) = rx.recv().await {
        engine.observe(sample);
    }
    drop(engine.alerts);
    if let Err(e) = history::save_state(&engine.statuses).await {
        tracing::error!("Cannot save state: {e}");
    }
    if let Err(e) = history::save_cache(&engine.statuses) {
        tracing::error!("Cannot save history: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{sample, target};

    #[tokio::test]
    async fn updates_are_deltas_and_cancelled_workers_cannot_change_new_targets() {
        let path = std::env::temp_dir().join(format!("nw-{}.json", uuid::Uuid::new_v4()));
        let mut store = Store::open(path.clone()).await.unwrap();
        store.current.targets = vec![target()];
        let (alerts, mut inbox) = mpsc::channel(1);
        let mut engine = Engine {
            store,
            statuses: StatusMap::new(),
            workers: HashMap::new(),
            permits: Arc::new(Semaphore::new(0)),
            samples: mpsc::channel(1).0,
            alerts,
            updates: broadcast::channel(8).0,
            dirty: false,
        };
        engine.reconcile();
        let (_, mut updates) = engine.subscribe(None);
        let worker = engine.workers["test"].id();
        let result = |success| Sample {
            id: "test".into(),
            worker,
            record: sample(success, 0),
        };
        engine.store.current.alert = serde_json::from_value(serde_json::json!({
            "enabled": true,
            "webhooks":[{"name":"local","url":"http://127.0.0.1","enabled":true}]
        }))
        .unwrap();
        for up in [true, false, false, true] {
            engine.observe(result(up));
        }
        assert!(inbox.try_recv().is_err());
        assert_eq!(engine.statuses["test"].runtime.current_state, Some(true));
        let delta: serde_json::Value =
            serde_json::from_str(&updates.try_recv().unwrap().unwrap()).unwrap();
        assert!(delta.get("records").is_none());
        assert_eq!(delta["record"]["success"], true);
        for _ in 0..3 {
            engine.observe(result(false));
        }
        assert!(!inbox.try_recv().unwrap().record.success);
        engine.store.current.targets[0].name = "New title".into();
        engine.reconcile();
        assert_eq!(engine.workers["test"].id(), worker);
        assert_eq!(engine.statuses["test"].records.len(), 7);
        engine.store.current.targets[0].port = Some(81);
        engine.reconcile();
        engine.observe(result(true));
        assert!(engine.statuses["test"].records.is_empty());
        let (_, mut changes) = engine.subscribe(None);
        engine.store.current.targets.clear();
        engine.reconcile();
        assert!(changes.try_recv().unwrap().is_none());
        assert!(engine.workers.is_empty() && engine.subscribe(None).0.targets.is_empty());
        std::fs::remove_file(path).unwrap();
    }
}
