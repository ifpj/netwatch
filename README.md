# NetWatch

一个基于 Rust 的轻量级网络监控工具，支持 TCP、ICMP (Ping)、DNS 以及 HTTP/HTTPS 协议监控，提供现代化 Web 界面和灵活的 Webhook 告警功能。

## 调度与状态

- 每个目标从启动起独立按 10 秒周期探测，全局最多 64 个并发探测。同一目标不会重叠执行。
- 首次样本确认初始状态，不发送告警。此后连续 `threshold` 次探测结果与已确认状态相反才切换，默认 3 次。修改阈值会清零待确认计数。
- 名称变更保留历史。变更主机、端口或协议会创建新的探测任务并重置状态与记录。删除目标也会清除历史。
- 可用率按选定时间内成功样本占比计算。平均延迟只统计成功且有延迟数据的样本。事件日志显示所选时段内最近 20 条已确认的状态变化。

## 配置与持久化

- `config.json` 只保存用户配置。每秒检查磁盘变化，解析或校验失败时沿用上一次有效配置。首次升级时，若无 `state.json` 且目标 ID 没有旧缓存，会从旧配置读取 `last_known_state`。下次通过网页保存时移除此字段。
- `state.json` 保存已确认状态和待确认次数。状态改变后每秒合并写入，退出时再写一次。
- `cache.json` 在 SIGINT 或 SIGTERM 时保存历史，支持读取旧版缓存。进程异常退出时可能丢失上次正常关机后的探测记录。旧缓存中没有明确标记的状态变更不会生成事件。
- 保留期为 1–365 天，默认 3 天。恢复、修改保留期和写入新样本时按实际时间清理。
- 每个实例应使用独立工作目录。指定 `-c` 仅改变配置文件路径，状态和缓存文件仍位于工作目录。

## Web API

- `GET /api/config` 返回配置及版本标识 `ETag`。调用 `POST /api/config` 提交完整配置时可带 `If-Match`，避免覆盖较新的版本。发生配置冲突时返回 HTTP 409。
- `GET /api/events?seconds=3600` 以 SSE 订阅最近一小时。省略 `seconds` 时返回整个保留期。更改配置、重新连接或订阅积压后，使用新快照替换本地数据。
- `init` 事件包含 `now`（毫秒）、`data_retention_days` 和 `targets`。目标包含 `target`、`current_state`、`latest`、`records` 与 `events`。记录从新到旧排列，每项为 `[时间戳毫秒, 是否成功, 延迟毫秒或 null]`。
- `update` 事件仅包含 `id`、`current_state` 和一条 `record`。其中 `record.changed` 为真时才生成事件。旧版 SSE 客户端需要同步升级。

## Webhook 告警

- 同级并发发送，优先级数字越小越先发送。同组有任意成功就停止，全部失败才会尝试下一组。
- 每次请求超时 5 秒。网络错误、HTTP 408、429 及 5xx 最多重试两次，分别等待 1 秒和 2 秒。失败会写入日志。
- 模板支持 JSON 字符串值或纯文本。可使用 `{{TARGET}}`、`{{HOST}}`、`{{STATUS}}`、`{{TIME}}`、`{{MESSAGE}}`。网页测试从浏览器发出请求，实际告警由服务端发送。
- 告警队列保存在内存中，容量为 256 条。队列满时记录发送失败，关闭时最多等待 30 秒。

## 测试

```bash
cargo test
node --test tests/metrics.test.cjs
```

## 编译指南 (Build)

本项目提供了 `Makefile` 以简化多架构编译。

### 前置要求

- Rust (Cargo)
- **交叉编译工具链**:
  - x86_64 musl: 需要 `x86_64-linux-gcc`
  - AArch64 musl: 需要 `aarch64-linux-gcc`

### 常用命令

```bash
# 编译 x86_64 Musl (静态链接，单文件，使用 x86_64-linux-gcc)
make x86_64

# 编译 AArch64 Musl (静态链接，单文件，使用 aarch64-linux-gcc)
make aarch64
```

## 配置文件 (`config.json`)

```json
{
  "targets": [
    {
      "id": "uuid-1",
      "name": "Local SSH",
      "host": "127.0.0.1",
      "protocol": "TCP",
      "threshold": 3,
      "port": 22
    },
    {
      "id": "uuid-2",
      "name": "Google",
      "host": "www.google.com",
      "protocol": "HTTPS",
      "port": 443
    }
  ],
  "alert": {
    "enabled": true,
    "webhooks": [
      {
        "id": "w_1",
        "name": "Telegram",
        "priority": 1,
        "url": "https://api.telegram.org/bot<TOKEN>/sendMessage",
        "template": "{ \"chat_id\": \"<CHAT_ID>\", \"text\": \"{{STATUS}} {{TARGET}} {{HOST}} {{TIME}} {{MESSAGE}}\" }",
        "enabled": true
      }
    ]
  },
  "data_retention_days": 3
}
```

## 运行

直接运行：

```bash
./netwatch
```

**命令行参数：**

- `-d <directory>`: 指定运行工作目录（配置文件和缓存文件将在此目录下查找/创建）。
- `-c <config_path>`: 指定配置文件路径（覆盖默认的 `config.json`）。

示例：

```bash
# 指定工作目录
./netwatch -d /opt/netwatch

# 指定配置文件
./netwatch -c /etc/netwatch/my_config.json
```

日志级别可通过 `RUST_LOG` 环境变量控制，默认为 `info`。
