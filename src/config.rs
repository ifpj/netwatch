use crate::model::{AppConfig, Protocol, Target};
use anyhow::{ensure, Context};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use tokio::fs;
use uuid::Uuid;

pub async fn replace_file(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let tmp = path.with_file_name(format!(".netwatch-{}.tmp", Uuid::new_v4()));
    let result = async {
        fs::write(&tmp, bytes).await?;
        fs::rename(&tmp, path).await
    }
    .await;
    if result.is_err() {
        let _ = fs::remove_file(&tmp).await;
    }
    result.with_context(|| format!("Failed to replace {}", path.display()))
}

fn validate(config: &AppConfig) -> anyhow::Result<()> {
    ensure!(
        (1..=365).contains(&config.data_retention_days),
        "保留时间应为 1–365 天"
    );
    let mut ids = HashSet::new();
    for target in &config.targets {
        ensure!(
            !target.id.trim().is_empty() && ids.insert(&target.id),
            "监控目标 ID 为空或重复"
        );
        ensure!(
            !target.host.trim().is_empty() && target.port != Some(0),
            "目标地址或端口无效"
        );
    }
    Ok(())
}

fn parse(text: &str) -> anyhow::Result<AppConfig> {
    let config = serde_json::from_str(text).context("配置文件格式错误")?;
    validate(&config)?;
    Ok(config)
}

// 只有监控主循环持有 Store。配置保存、外部文件重载与发布按顺序完成。
pub struct Store {
    path: PathBuf,
    source: String,
    pub revision: String,
    pub current: AppConfig,
}

impl Store {
    pub async fn open(path: PathBuf) -> anyhow::Result<Self> {
        let source = match fs::read_to_string(&path).await {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let text = serde_json::to_string_pretty(&get_default_config())?;
                replace_file(&path, text.as_bytes()).await?;
                text
            }
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            path,
            current: parse(&source)?,
            source,
            revision: new_revision(),
        })
    }

    // 迁移入口只在启动时使用。正常的配置模型和更新请求都不包含运行状态。
    pub fn legacy_states(&self) -> HashMap<String, bool> {
        #[derive(serde::Deserialize)]
        struct LegacyConfig {
            targets: Vec<LegacyTarget>,
        }
        #[derive(serde::Deserialize)]
        struct LegacyTarget {
            id: String,
            last_known_state: Option<bool>,
        }

        let Ok(legacy) = serde_json::from_str::<LegacyConfig>(&self.source) else {
            return HashMap::new();
        };
        legacy
            .targets
            .into_iter()
            .filter_map(|t| t.last_known_state.map(|up| (t.id, up)))
            .collect()
    }

    pub async fn reload(&mut self) -> anyhow::Result<bool> {
        let text = fs::read_to_string(&self.path).await?;
        if text == self.source {
            return Ok(false);
        }
        let config = parse(&text)?;
        self.publish(config, text);
        Ok(true)
    }

    pub async fn save(&mut self, config: AppConfig, expected: Option<&str>) -> anyhow::Result<()> {
        validate(&config)?;
        ensure!(
            expected.is_none_or(|e| e == self.revision)
                && fs::read_to_string(&self.path).await? == self.source,
            "配置已变更，请重新打开设置后再保存"
        );
        let text = serde_json::to_string_pretty(&config)?;
        replace_file(&self.path, text.as_bytes()).await?;
        self.publish(config, text);
        Ok(())
    }

    fn publish(&mut self, config: AppConfig, text: String) {
        self.current = config;
        self.source = text;
        self.revision = new_revision();
    }
}

fn new_revision() -> String {
    format!("\"{}\"", Uuid::new_v4())
}

fn get_default_config() -> AppConfig {
    AppConfig {
        targets: vec![
            Target {
                id: "1".to_string(),
                host: "8.8.8.8".to_string(),
                port: Some(53),
                name: "Google DNS (TCP)".to_string(),
                protocol: Protocol::Tcp,
                threshold: 3,
            },
            Target {
                id: "2".to_string(),
                host: "1.1.1.1".to_string(),
                port: None,
                name: "Cloudflare Ping".to_string(),
                protocol: Protocol::Icmp,
                threshold: 3,
            },
            Target {
                id: "3".to_string(),
                host: "8.8.8.8".to_string(),
                port: Some(53),
                name: "Google DNS Query".to_string(),
                protocol: Protocol::Dns,
                threshold: 3,
            },
            Target {
                id: "4".to_string(),
                host: "www.google.com".to_string(),
                port: None,
                name: "Google Web (HTTPS)".to_string(),
                protocol: Protocol::Https,
                threshold: 3,
            },
        ],
        alert: Default::default(),
        data_retention_days: 3,
    }
}
