use crate::model::{AlertConfig, ProbeRecord, Target, WebhookConfig};
use anyhow::bail;
use futures::future::join_all;
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::sync::mpsc;

pub struct Alert {
    pub target: Target,
    pub record: ProbeRecord,
    pub config: AlertConfig,
}

pub async fn run(mut rx: mpsc::Receiver<Alert>) {
    let client = Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("Webhook client");
    // 不同目标并发投递，同一目标按状态变化顺序发送。
    let mut batch = Vec::with_capacity(8);
    while rx.recv_many(&mut batch, 8).await > 0 {
        let mut targets = BTreeMap::<&str, Vec<_>>::new();
        for alert in &batch {
            targets.entry(&alert.target.id).or_default().push(alert);
        }
        join_all(targets.into_values().map(|alerts| async {
            for alert in alerts {
                if let Err(e) = send_alert(&client, alert).await {
                    tracing::error!("Alert for {} failed: {e}", alert.target.name);
                }
            }
        }))
        .await;
        batch.clear();
    }
}

async fn send_alert(client: &Client, alert: &Alert) -> anyhow::Result<()> {
    let mut groups = BTreeMap::<u8, Vec<_>>::new();
    for hook in &alert.config.webhooks {
        if hook.enabled && !hook.url.trim().is_empty() {
            groups.entry(hook.priority).or_default().push(hook);
        }
    }
    if groups.is_empty() {
        return Ok(());
    }
    for group in groups.values() {
        let results = join_all(group.iter().map(|hook| deliver(client, hook, alert))).await;
        if results.contains(&true) {
            return Ok(());
        }
    }
    bail!("all webhook deliveries failed")
}

async fn deliver(client: &Client, hook: &WebhookConfig, alert: &Alert) -> bool {
    let payload = build_payload(hook, alert);
    for attempt in 1..=3 {
        match client.post(&hook.url).json(&payload).send().await {
            Ok(res) if res.status().is_success() => {
                tracing::info!("Webhook '{}' delivered on attempt {attempt}", hook.name);
                return true;
            }
            Ok(res) => {
                let status = res.status();
                tracing::warn!("Webhook '{}' attempt {attempt}: {status}", hook.name);
                if !status.is_server_error() && !matches!(status.as_u16(), 408 | 429) {
                    break;
                }
            }
            Err(e) => tracing::warn!(
                "Webhook '{}' attempt {attempt}: {}",
                hook.name,
                e.without_url()
            ),
        }
        if attempt < 3 {
            tokio::time::sleep(Duration::from_secs(attempt)).await;
        }
    }
    false
}

fn build_payload(hook: &WebhookConfig, alert: &Alert) -> Value {
    let target = &alert.target;
    let status = if alert.record.success {
        "🟢 UP"
    } else {
        "🔴 DOWN"
    };
    let time = alert
        .record
        .timestamp
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let message = alert.record.message.as_deref().unwrap_or("");
    let Some(template) = &hook.template else {
        return json!({"target": target.name, "host": target.host, "status": status,
                      "timestamp": time, "message": message});
    };
    let mut body = serde_json::from_str(template).unwrap_or_else(|_| json!({"text":template}));
    // 先解析 JSON，再逐个替换字符串，避免特殊字符改变原有字段或触发二次替换。
    interpolate(
        &mut body,
        &[
            ("{{TARGET}}", &target.name),
            ("{{HOST}}", &target.host),
            ("{{STATUS}}", status),
            ("{{TIME}}", &time),
            ("{{MESSAGE}}", message),
        ],
    );
    body
}

fn interpolate(value: &mut Value, vars: &[(&str, &str)]) {
    match value {
        Value::Array(array) => array.iter_mut().for_each(|v| interpolate(v, vars)),
        Value::Object(map) => map.values_mut().for_each(|v| interpolate(v, vars)),
        Value::String(s) => {
            let mut out = String::new();
            let mut rest = s.as_str();
            while let Some((start, (token, replacement))) = vars
                .iter()
                .filter_map(|pair| rest.find(pair.0).map(|pos| (pos, pair)))
                .min_by_key(|item| item.0)
            {
                out.push_str(&rest[..start]);
                out.push_str(replacement);
                rest = &rest[start + token.len()..];
            }
            out.push_str(rest);
            *s = out;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{sample, target};

    fn alert() -> Alert {
        Alert {
            target: target(),
            record: sample(false, 0),
            config: AlertConfig {
                enabled: true,
                webhooks: vec![],
            },
        }
    }

    #[test]
    fn nested_templates_are_escaped_once() {
        let mut alert = alert();
        alert.target.name = "{{MESSAGE}}".into();
        alert.record.message = Some("error in \"path\"\n\\end".into());
        let hook = WebhookConfig {
            id: "1".into(),
            name: "a".into(),
            enabled: true,
            priority: 1,
            url: String::new(),
            template: Some(r#"{"chat_id":42,"lines":["{{TARGET}}","{{MESSAGE}}"]}"#.to_owned()),
        };
        assert_eq!(
            build_payload(&hook, &alert),
            json!({"chat_id":42,"lines":["{{MESSAGE}}","error in \"path\"\n\\end"]})
        );
    }

    #[tokio::test]
    async fn transient_retry_priority_and_total_failure() {
        use axum::{http::StatusCode, routing::post, Router};
        use std::sync::{
            atomic::{AtomicUsize, Ordering::SeqCst},
            Arc,
        };
        let count = Arc::new(AtomicUsize::new(0));
        let mock = count.clone();
        let app = Router::new().route(
            "/",
            post(move || async move {
                match mock.fetch_add(1, SeqCst) {
                    0 => StatusCode::SERVICE_UNAVAILABLE,
                    1 => StatusCode::OK,
                    _ => StatusCode::BAD_REQUEST,
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut item = alert();
        for priority in [1, 2] {
            item.config.webhooks.push(WebhookConfig {
                id: priority.to_string(),
                name: "test".into(),
                priority,
                enabled: true,
                template: None,
                url: format!("http://{}/", listener.local_addr().unwrap()),
            });
        }
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = Client::builder().no_proxy().build().unwrap();
        send_alert(&client, &item).await.unwrap();
        assert_eq!(count.load(SeqCst), 2);
        assert!(send_alert(&client, &item).await.is_err());
        assert_eq!(count.load(SeqCst), 4);
        server.abort();
    }
}
