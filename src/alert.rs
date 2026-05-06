use crate::model::{AlertConfig, Target};
use serde_json::json;

pub async fn send_alert(
    target: &Target,
    is_online: bool,
    config: &AlertConfig,
    extra_msg: Option<&str>,
) -> anyhow::Result<()> {
    if !config.enabled {
        return Ok(());
    }

    let status_text = if is_online { "🟢 UP" } else { "🔴 DOWN" };
    let timestamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let detail = extra_msg.unwrap_or("");

    // 按优先级分组（数字越小越优先）
    let mut webhooks_by_priority: std::collections::BTreeMap<u8, Vec<_>> =
        std::collections::BTreeMap::new();
    for webhook in &config.webhooks {
        if !webhook.enabled || webhook.url.is_empty() {
            continue;
        }
        webhooks_by_priority
            .entry(webhook.priority)
            .or_default()
            .push(webhook);
    }

    let client = reqwest::Client::new();

    // 按优先级从高到低（数字从小到大）处理
    for webhooks in webhooks_by_priority.values() {
        let mut any_success = false;

        // 并发发送当前优先级的所有webhook
        let mut handles = vec![];
        for webhook in webhooks {
            let payload = build_payload(webhook, target, status_text, &timestamp, detail);
            let client = client.clone();
            let url = webhook.url.clone();
            let name = webhook.name.clone();

            handles.push(tokio::spawn(async move {
                tracing::debug!("Sending webhook to {}", url);
                match client.post(&url).json(&payload).send().await {
                    Ok(res) => {
                        if res.status().is_success() {
                            tracing::debug!("Webhook '{}' sent successfully to {}", name, url);
                            true
                        } else {
                            tracing::error!(
                                "Webhook '{}' failed with status {}: {}",
                                name,
                                res.status(),
                                url
                            );
                            if let Ok(text) = res.text().await {
                                tracing::error!("Response body: {}", text);
                            }
                            false
                        }
                    }
                    Err(e) => {
                        tracing::error!("Failed to send Webhook '{}' to {}: {}", name, url, e);
                        false
                    }
                }
            }));
        }

        // 等待当前优先级的所有webhook完成
        for handle in handles {
            if let Ok(true) = handle.await {
                any_success = true;
            }
        }

        // 如果当前优先级有任意一个成功，不发送更低优先级的webhook
        if any_success {
            tracing::debug!("Priority webhook succeeded, skipping lower priority webhooks");
            break;
        }

        tracing::debug!("All webhooks at current priority failed, trying next priority");
    }

    Ok(())
}

fn build_payload(
    webhook: &crate::model::WebhookConfig,
    target: &Target,
    status_text: &str,
    timestamp: &str,
    detail: &str,
) -> serde_json::Value {
    if let Some(tmpl) = &webhook.template {
        let mut body = tmpl.clone();
        body = body.replace("{{TARGET}}", &target.name);
        body = body.replace("{{HOST}}", &target.host);
        body = body.replace("{{STATUS}}", status_text);
        body = body.replace("{{TIME}}", timestamp);
        body = body.replace("{{MESSAGE}}", detail);

        match serde_json::from_str::<serde_json::Value>(&body) {
            Ok(v) => v,
            Err(_) => json!({ "text": body }),
        }
    } else {
        json!({
            "target": target.name,
            "host": target.host,
            "status": status_text,
            "timestamp": timestamp,
            "message": detail
        })
    }
}
