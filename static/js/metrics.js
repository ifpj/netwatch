// 快照和增量都按服务器时间统计。history 中每项按 [毫秒, 成功, 延迟] 排列。
const BARS = 60;

function summarize(records, start, end) {
  const bars = Array.from({ length: BARS }, () => ({
    count: 0,
    ok: 0,
    latencies: 0,
    sum: 0,
  }));
  // 十分钟窗口只有约 60 次探测，分桶不应比实际采样更密。
  const points = end - start <= 600000 ? 60 : 120;
  const trend = Array.from({ length: points }, () => ({ count: 0, sum: 0 }));
  let total = 0,
    ok = 0,
    latencyCount = 0,
    sum = 0,
    min = Infinity,
    max = -Infinity;
  for (const [time, success, latency] of records) {
    if (time < start || time > end) continue;
    const position = (time - start) / (end - start);
    const bar = bars[Math.min(BARS - 1, Math.floor(position * BARS))];
    bar.count++;
    total++;
    if (!success) continue;
    ok++;
    bar.ok++;
    if (!Number.isFinite(latency)) continue;
    latencyCount++;
    sum += latency;
    min = Math.min(min, latency);
    max = Math.max(max, latency);
    bar.latencies++;
    bar.sum += latency;
    const point = trend[Math.min(points - 1, Math.floor(position * points))];
    point.count++;
    point.sum += latency;
  }
  return { start, end, total, ok, latencyCount, sum, min, max, bars, trend };
}

function applyUpdate(item, { current_state, record }, cutoff) {
  item.current_state = current_state;
  item.latest = record;
  item.records.unshift([
    Date.parse(record.timestamp),
    record.success,
    record.latency_ms,
  ]);
  while (item.records.length && item.records.at(-1)[0] < cutoff)
    item.records.pop();
  if (record.changed) {
    item.events.unshift(record);
    item.events.length = Math.min(20, item.events.length);
  }
}

function combine(items, duration) {
  const summary = summarize([], 0, duration);
  const counts = { true: 0, false: 0, null: 0 };
  for (const item of items) {
    counts[item.current_state]++;
    const row = item.stats;
    for (const key of ["total", "ok", "sum", "latencyCount"])
      summary[key] += row[key];
    summary.max = Math.max(summary.max, row.max);
    summary.min = Math.min(summary.min, row.min);
    row.trend.forEach(({ sum, count }, i) => {
      summary.trend[i].sum += sum;
      summary.trend[i].count += count;
    });
  }
  return { ...summary, counts };
}

if (typeof module !== "undefined")
  module.exports = { summarize, applyUpdate, combine };
