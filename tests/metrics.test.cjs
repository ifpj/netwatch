const { test } = require("node:test");
const assert = require("node:assert/strict");
const { summarize, combine, applyUpdate } = require("../static/js/metrics.js");

test("10-minute statistics exclude old and future samples", () => {
  const stats = summarize(
    [
      [5_000, true, 25],
      [-1_200_000, false, null],
      [605_000, false, null],
    ],
    0,
    600_000,
  );
  assert.equal(stats.ok / stats.total, 1);
  assert.equal(stats.trend.length, 60);
  assert.equal(stats.bars[0].ok, 1);
});

test("only measured successes count towards latency, including zero", () => {
  const a = summarize(
    [
      [0, true, 40],
      [2, false, null],
      [3, true, null],
      [4, true, 0],
    ],
    0,
    600_000,
  );
  const b = summarize([[600_000, true, 20]], 0, 600_000);
  assert.equal(a.bars[0].sum / a.bars[0].latencies, 20);
  assert.equal(b.bars.at(-1).count, 1);
  const stats = combine(
    [
      { stats: a, current_state: true },
      { stats: b, current_state: null },
    ],
    600_000,
  );
  assert.equal(stats.sum / stats.latencyCount, 20);
  assert.equal(stats.min, 0);
  assert.equal(stats.ok / stats.total, 0.8);
  assert.equal(stats.counts.null, 1);
});

test("a raw failure is not an incident, confirmed events are bounded", () => {
  const item = { current_state: true, records: [[0, true, 5]], events: [] };
  const record = {
    timestamp: new Date(1000).toISOString(),
    success: false,
    latency_ms: null,
  };
  applyUpdate(item, { current_state: true, record }, 500);
  assert.equal(item.records.length, 1);
  assert.equal(item.events.length, 0);
  assert.equal(item.current_state, true);
  for (let i = 0; i < 21; i++)
    applyUpdate(
      item,
      { current_state: false, record: { ...record, changed: true } },
      500,
    );
  assert.equal(item.events.length, 20);
  assert.equal(item.current_state, false);
});
