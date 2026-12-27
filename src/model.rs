use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "UPPERCASE")]
pub enum Protocol {
    Tcp,
    Icmp,
    Dns,
    Http,
    Https,
    HttpHead,
    HttpsHead,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Target {
    pub id: String,
    pub host: String,      // IP or Domain
    pub port: Option<u16>, // ICMP 不需要端口
    pub name: String,
    #[serde(default = "default_proto")]
    pub protocol: Protocol,

    #[serde(default = "default_threshold")]
    pub threshold: u8,
}

fn default_proto() -> Protocol {
    Protocol::Tcp
}
fn default_threshold() -> u8 {
    3
}

impl Target {
    pub fn same_endpoint(&self, other: &Self) -> bool {
        self.id == other.id
            && self.protocol == other.protocol
            && self.host == other.host
            && self.port == other.port
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AlertConfig {
    pub enabled: bool,
    #[serde(default)]
    pub webhooks: Vec<WebhookConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookConfig {
    #[serde(default = "generate_uuid")]
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub template: Option<String>, // Optional override
    pub enabled: bool,
    #[serde(default = "default_priority")]
    pub priority: u8,
}

fn default_priority() -> u8 {
    1
}

fn generate_uuid() -> String {
    Uuid::new_v4().to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub targets: Vec<Target>,
    pub alert: AlertConfig,
    #[serde(default = "default_retention_days")]
    pub data_retention_days: u64,
}

fn default_retention_days() -> u64 {
    3
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeRecord {
    pub timestamp: DateTime<Local>,
    pub latency_ms: Option<f32>,
    pub success: bool,
    pub message: Option<String>,
    // 只有确认的状态变更才进入事件日志。旧缓存不推断告警。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeState {
    pub current_state: Option<bool>,
    // 布尔状态只有一个相反方向，同向样本会清空计数。
    #[serde(default)]
    pub pending: u8,
}

impl RuntimeState {
    fn observe(&mut self, success: bool, threshold: u8) -> bool {
        match self.current_state {
            Some(current) if current != success => {
                self.pending = self.pending.saturating_add(1);
                if self.pending < threshold.max(1) {
                    return false;
                }
                self.pending = 0;
                self.current_state = Some(success);
                true
            }
            _ => {
                self.current_state = Some(success);
                self.pending = 0;
                false
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MonitorStatus {
    pub target: Target,
    #[serde(flatten)]
    pub runtime: RuntimeState,
    #[serde(default)]
    pub records: VecDeque<ProbeRecord>,
}

impl MonitorStatus {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            runtime: RuntimeState::default(),
            records: VecDeque::new(),
        }
    }

    pub fn reconfigure(&mut self, target: &Target, cutoff: DateTime<Local>) {
        if !self.target.same_endpoint(target) {
            *self = Self::new(target.clone());
            return;
        }
        if self.target.threshold != target.threshold {
            self.runtime.pending = 0;
        }
        self.target = target.clone();
        self.prune(cutoff);
        if self.records.len() < self.records.capacity() / 2 {
            self.records.shrink_to_fit();
        }
    }

    pub fn prune(&mut self, cutoff: DateTime<Local>) {
        while self.records.back().is_some_and(|r| r.timestamp < cutoff) {
            self.records.pop_back();
        }
    }

    pub fn record(&mut self, mut sample: ProbeRecord, cutoff: DateTime<Local>) -> &ProbeRecord {
        sample.changed = self.runtime.observe(sample.success, self.target.threshold);
        self.prune(cutoff);
        self.records.push_front(sample);
        &self.records[0]
    }

    pub fn view(&self, cutoff: DateTime<Local>) -> TargetView {
        let mut events = Vec::new();
        let records = self
            .records
            .iter()
            .take_while(|r| r.timestamp >= cutoff)
            .map(|r| {
                if r.changed && events.len() < 20 {
                    events.push(r.clone());
                }
                (r.timestamp.timestamp_millis(), r.success, r.latency_ms)
            })
            .collect();
        TargetView {
            target: self.target.clone(),
            current_state: self.runtime.current_state,
            latest: self
                .records
                .front()
                .filter(|r| r.timestamp >= cutoff)
                .cloned(),
            records,
            events,
        }
    }
}

#[derive(Serialize)]
pub struct TargetView {
    pub target: Target,
    pub current_state: Option<bool>,
    pub latest: Option<ProbeRecord>,
    // 最新在前，历史样本只传绘图需要的时间、结果、延迟。
    pub records: Vec<(i64, bool, Option<f32>)>,
    pub events: Vec<ProbeRecord>,
}

#[derive(Serialize)]
pub struct Snapshot {
    pub targets: Vec<TargetView>,
    pub data_retention_days: u64,
    pub now: i64,
}

#[derive(Serialize)]
pub struct Update<'a> {
    pub id: &'a str,
    pub current_state: Option<bool>,
    pub record: &'a ProbeRecord,
}
