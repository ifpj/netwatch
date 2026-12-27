const $ = (selector) => document.querySelector(selector);
const icons = {
  activity: "M2 12h5l3-8 4 16 3-8h5",
  log: "M6 5h15M6 12h15M6 19h15M2 5h.1M2 12h.1M2 19h.1",
  settings:
    "M9 3l.6-1h4.8L15 4l2 .9 2-.4 2.5 4-1.5 1.8v3.4l1.5 1.8-2.5 4-2-.4-2 .9-.6 2H9.6L9 20l-2-.9-2 .4-2.5-4L4 14v-4L2.5 8.5l2.5-4 2 .4L9 4z M15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0",
  search: "M17 17l5 5M19 10.5a8.5 8.5 0 1 1-17 0 8.5 8.5 0 1 1 17 0",
  plus: "M5 12h14M12 5v14",
  close: "M5 5l14 14M5 19 19 5",
  trash: "M3 6h18M9 6V3h6v3M5 6l1 15h12l1-15M10 10v7m4-7v7",
  arrow: "M3 12h17m-6-6 6 6-6 6",
  chevron: "m6 9 6 6 6-6",
  edit: "M17 3a2.8 2.8 0 0 1 4 4L8 20l-6 2 2-6zM14 6l4 4",
  web: "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M2 12h20M12 2c6 5 6 15 0 20-6-5-6-15 0-20",
  tcp: "M3 4h18v6H3zM3 14h18v6H3zM6 7h1M6 17h1",
  dns: "M9 2h6v6H9zM2 16h6v6H2zM16 16h6v6h-6zM12 8v4m-7 4v-4h14v4",
  icmp: "M5.3 5a10 10 0 0 0 0 14M18.7 5a10 10 0 0 1 0 14M8.2 8a5.5 5.5 0 0 0 0 8M15.8 8a5.5 5.5 0 0 1 0 8M13 12a1 1 0 1 1-2 0 1 1 0 1 1 2 0",
  recovered: "m5 16 7-8 7 8",
  failed: "m5 8 7 8 7-8",
};
function icon(name) {
  return (
    '<svg aria-hidden="true" class="icon" viewBox="0 0 24 24"><path d="' +
    icons[name] +
    '"/></svg>'
  );
}
function paintIcons(root) {
  root
    .querySelectorAll("[data-icon]")
    .forEach((node) => (node.outerHTML = icon(node.dataset.icon)));
}
paintIcons(document);
const targets = new Map();
const dirty = new Set();
let stream,
  seconds = "3600",
  days = 3,
  serverTime = 0,
  seenAt = 0,
  frame = 0;
let chart,
  eventLog = false;
const clock = new Intl.DateTimeFormat("zh-CN", {
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hourCycle: "h23",
});
const pad = (value) => String(value).padStart(2, "0");
function dateTime(time, withDate = true) {
  const d = new Date(time);
  return (
    (withDate ? pad(d.getMonth() + 1) + "/" + pad(d.getDate()) + " " : "") +
    clock.format(d)
  );
}
const rate = (ok, total) =>
  total ? ((100 * ok) / total).toFixed(2) + "%" : "—";
const ms = (value) =>
  Number.isFinite(value) ? value.toFixed(value < 1 ? 2 : 1) : "—";
let windowMs = 3600000;
const now = () => serverTime + performance.now() - seenAt;
function setTime(time) {
  serverTime = time;
  seenAt = performance.now();
  $("#sync").textContent = dateTime(time, false);
}

function connection(label, live) {
  $("#connection").textContent = label;
  $(".server .dot").classList.toggle("up", live);
}
function connect() {
  stream?.close();
  hideTip();
  connection("连接中", false);
  const source = new EventSource(
    "/api/events" + (seconds === "all" ? "" : "?seconds=" + seconds),
  );
  stream = source;
  source.addEventListener("init", (e) => {
    if (source !== stream) return;
    const data = JSON.parse(e.data);
    setTime(data.now);
    days = data.data_retention_days;
    windowMs = 1000 * (seconds === "all" ? days * 86400 : Number(seconds));
    $('[data-seconds="all"]').textContent = days + " 天";
    $('[data-seconds="86400"]').hidden = days === 1 && seconds !== "86400";
    targets.clear();
    dirty.clear();
    $("#targets").replaceChildren();
    for (const item of data.targets) {
      targets.set(item.target.id, item);
      item.row = createRow(item);
      $("#targets").append(item.row);
      dirty.add(item);
    }
    connection("实时同步", true);
    schedule();
  });
  source.addEventListener("update", (e) => {
    if (source !== stream) return;
    const update = JSON.parse(e.data);
    const item = targets.get(update.id);
    if (!item) return connect();
    setTime(Math.max(serverTime, Date.parse(update.record.timestamp)));
    applyUpdate(item, update, serverTime - windowMs);
    dirty.add(item);
    schedule();
  });
  source.onerror = () => {
    if (source === stream) connection("正在重连", false);
  };
}
function schedule() {
  if (!frame) frame = requestAnimationFrame(render);
}
function render() {
  frame = 0;
  const end = now(),
    start = end - windowMs;
  for (const item of dirty) {
    item.stats = summarize(item.records, start, end);
    renderRow(item);
  }
  dirty.clear();
  filterTargets();
  const stats = combine(targets.values(), end - start);
  $("#online").textContent = stats.counts.true;
  $("#offline").textContent = stats.counts.false;
  $("#pending").textContent = stats.counts.null;
  $("#uptime").textContent = rate(stats.ok, stats.total);
  const ticks = 88;
  const ratio = stats.total ? stats.ok / stats.total : 0;
  const active =
    stats.ok === stats.total
      ? ticks
      : Math.min(ticks - 1, Math.round(ticks * ratio));
  $("#gauge").innerHTML = Array.from(
    { length: ticks },
    (_, i) =>
      `<path transform="rotate(${(360 * i) / ticks} 80 80)" d="M80 3v14" stroke="${!stats.total ? "var(--blank)" : i < active ? "var(--green)" : "var(--red)"}" stroke-width="3"/>`,
  ).join("");
  $("#average").textContent = ms(stats.sum / stats.latencyCount);
  $("#min").textContent = ms(stats.min);
  $("#max").textContent = ms(stats.max);
  chart = {
    start,
    end,
    values: stats.trend.map((b) => (b.count ? b.sum / b.count : null)),
  };
  renderChart();
  renderEvents(start);
}

function createRow(item) {
  const t = item.target;
  const row = document.createElement("div");
  row.className = "target-grid target";
  const type = t.protocol.startsWith("HTTP") ? "web" : t.protocol.toLowerCase();
  row.innerHTML = `<div class="identity"><div class="symbol">${icon(type)}</div><div><b></b><small></small></div></div>
  <span class="protocol"></span><div class="status"></div><div class="bars"></div>
  <div class="readings"><span class="ratio number"></span><span class="delay number"></span></div>
  <button class="icon-button edit" aria-label="编辑目标" title="编辑目标">${icon("edit")}</button>`;
  const address =
    t.host + (!t.host.includes("://") && t.port ? ":" + t.port : "");
  row.querySelector(".identity b").textContent = t.name;
  row.querySelector("small").textContent = address;
  row.querySelector(".identity").title = t.name + " · " + address;
  row.querySelector(".protocol").textContent = t.protocol;
  row.querySelector(".edit").onclick = () => openEditor(t);
  const bars = row.querySelector(".bars");
  bars.onpointermove = (e) => {
    const { left, width } = bars.getBoundingClientRect();
    const i = Math.max(
      0,
      Math.min(BARS - 1, Math.floor(((e.clientX - left) / width) * BARS)),
    );
    const { bars: bins, start, end } = item.stats;
    const bar = bins[i];
    const time = dateTime(start + ((end - start) * i) / BARS);
    tip(
      e,
      time +
        "\n" +
        (bar.count
          ? "成功 " +
            bar.ok +
            " / " +
            bar.count +
            "    平均 " +
            ms(bar.sum / bar.latencies) +
            " ms"
          : "暂无数据"),
    );
  };
  bars.onpointerleave = hideTip;
  return row;
}

function renderRow({ row, current_state: state, stats, latest }) {
  const status = row.querySelector(".status");
  status.className = "status " + (state === null ? "" : state ? "up" : "down");
  status.innerHTML =
    '<span class="dot"></span>' +
    (state === null ? "待探测" : state ? "在线" : "离线");
  status.title = latest?.message || "";
  row.querySelector(".bars").innerHTML = stats.bars
    .map((b) => {
      const type = !b.count
        ? ""
        : b.ok === b.count
          ? "ok"
          : b.ok
            ? "warn"
            : "fail";
      return '<i class="' + type + '"></i>';
    })
    .join("");
  row.querySelector(".ratio").textContent = rate(stats.ok, stats.total);
  const latency = latest?.latency_ms;
  row.querySelector(".delay").innerHTML = Number.isFinite(latency)
    ? ms(latency) + " <small>ms</small>"
    : "—";
  row.querySelector(".delay").title = latest
    ? dateTime(latest.timestamp) + " " + (latest.message || "")
    : "";
}
function filterTargets() {
  const term = $("#search").value.toLowerCase().trim();
  const state = $("#filter").value;
  let count = 0;
  for (const { target: t, row, current_state } of targets.values()) {
    row.hidden =
      (state !== "all" && String(current_state) !== state) ||
      ![t.name, t.host, t.protocol, String(t.port ?? "")].some((s) =>
        s.toLowerCase().includes(term),
      );
    if (!row.hidden) count++;
  }
  $("#target-count").textContent = count;
  $("#no-targets").hidden = count > 0;
  $("#no-targets").textContent = targets.size
    ? "没有匹配的监控目标"
    : "暂无监控目标，点击「添加目标」开始探测";
}
function renderEvents(start) {
  const events = [];
  for (const item of targets.values()) {
    for (const r of item.events) {
      const time = Date.parse(r.timestamp);
      if (time >= start)
        events.push({ time, record: r, name: item.target.name });
    }
  }
  events.sort((a, b) => b.time - a.time);
  const rows = events
    .slice(0, eventLog ? 20 : 5)
    .map(({ time, record, name }) => {
      const row = document.createElement("div");
      row.className = "log-grid event";
      row.innerHTML = `<time></time><span class="status ${record.success ? "up" : "down"}">${icon(record.success ? "recovered" : "failed")}${record.success ? "恢复在线" : "转为离线"}</span><b></b><span class="detail"></span>`;
      row.querySelector("time").textContent = dateTime(time);
      row.querySelector("b").textContent = name;
      row.querySelector(".detail").textContent =
        record.message || (record.success ? "连接恢复" : "连接失败");
      return row;
    });
  $("#no-events").hidden = !!rows.length;
  $("#events").replaceChildren(...rows);
}
function tip(e, text) {
  const tip = $("#tooltip");
  tip.textContent = text;
  tip.hidden = false;
  tip.style.left =
    Math.max(6, Math.min(innerWidth - tip.offsetWidth - 8, e.clientX + 12)) +
    "px";
  tip.style.top = Math.max(6, e.clientY - tip.offsetHeight - 12) + "px";
}
function hideTip() {
  $("#tooltip").hidden = true;
}
function renderChart() {
  const plot = $("#plot");
  if (!chart || !plot.clientWidth) return;
  const { values, start, end } = chart;
  const w = plot.clientWidth,
    h = plot.clientHeight;
  const max = Math.max(1, ...values);
  const step = 10 ** Math.floor(Math.log10(max / 3));
  const yMax = Math.ceil(max / 3 / step) * step * 3;
  const left = String(yMax).length > 3 ? 47 : 34;
  const x = (i) => left + ((w - left - 8) * i) / (values.length - 1);
  const y = (value) => 8 + (1 - value / yMax) * (h - 36);
  const parts = [
    '<defs><linearGradient id="fill" x1="0" y1="0" x2="0" y2="1"><stop stop-color="var(--accent)" stop-opacity=".23"/><stop offset="1" stop-color="var(--accent)" stop-opacity="0"/></linearGradient></defs>',
  ];
  for (let i = 0; i <= 3; i++) {
    const level = (yMax * i) / 3;
    parts.push(`<text x="${left - 9}" y="${y(level) + 4}" text-anchor="end">${+level.toFixed(2)}</text>
    <path d="M${left} ${y(level)}H${w - 6}" stroke="var(--line)" stroke-dasharray="3 4"/>`);
  }
  const multiDay = end - start > 86400000;
  const marks = multiDay
    ? Math.max(2, Math.min(6, Math.floor(w / 95)))
    : w < 480
      ? 3
      : 6;
  for (let i = 0; i <= marks; i++) {
    const t = start + (i * (end - start)) / marks;
    const label = dateTime(t, multiDay).slice(0, multiDay ? 11 : 5);
    parts.push(
      `<text x="${x((i / marks) * (values.length - 1))}" y="${h - 1}" text-anchor="${!i ? "start" : i === marks ? "end" : "middle"}">${i === marks ? "现在" : label}</text>`,
    );
  }
  let first = -1,
    last = -1,
    path = "";
  values.forEach((v, i) => {
    if (v === null) return;
    last = i;
    if (first === -1) first = i;
    path += (first === i ? "M" : "L") + x(i).toFixed(2) + " " + y(v).toFixed(2);
    if (values[i + 1] == null) {
      parts.push(`<path d="${path}L${x(i)} ${y(0)}H${x(first)}Z" fill="url(#fill)"/>
      <path d="${path}" fill="none" stroke="var(--accent)" stroke-linejoin="round" stroke-width="1.8"/>`);
      if (first === i)
        parts.push(
          `<circle cx="${x(i)}" cy="${y(v)}" r="2.5" fill="var(--accent)"/>`,
        );
      path = "";
      first = -1;
    }
  });
  if (last !== -1) {
    parts.push(`<circle cx="${x(last)}" cy="${y(values[last])}" r="5.5" fill="var(--accent)" opacity=".22"/>
    <circle cx="${x(last)}" cy="${y(values[last])}" r="3" fill="var(--accent)"/>`);
  } else
    parts.push(
      `<text x="${w / 2}" y="${h / 2 - 4}" text-anchor="middle">暂无成功探测样本</text>`,
    );
  plot.innerHTML =
    '<svg width="100%" height="100%">' +
    parts.join("") +
    "</svg><i hidden></i>";
  const ruler = plot.querySelector("i");
  plot.onpointermove = (e) => {
    const i = Math.max(
      0,
      Math.min(
        values.length - 1,
        Math.round(
          ((e.clientX - plot.getBoundingClientRect().left - left) /
            (w - left - 8)) *
            (values.length - 1),
        ),
      ),
    );
    ruler.hidden = false;
    ruler.style.left = x(i) + "px";
    tip(
      e,
      dateTime(start + ((end - start) * i) / values.length) +
        "\n" +
        (values[i] == null
          ? "无延迟数据"
          : "平均延迟 " + ms(values[i]) + " ms"),
    );
  };
  plot.onpointerleave = () => {
    ruler.hidden = true;
    hideTip();
  };
}

function route() {
  eventLog = location.hash === "#events";
  $("#page-title").textContent = eventLog ? "事件日志" : "网络概览";
  $("#overview").hidden = eventLog;
  $(".event-head").hidden = eventLog;
  $(".footnote").hidden = !eventLog;
  document.querySelectorAll("nav a").forEach((a) => {
    if (a.hash === (eventLog ? "#events" : "#overview"))
      a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  });
  if (serverTime) schedule();
  window.scrollTo(0, 0);
}

$(".ranges").onclick = (e) => {
  const button = e.target.closest("button");
  if (!button || button.dataset.seconds === seconds) return;
  seconds = button.dataset.seconds;
  $(".ranges [aria-pressed=true]").setAttribute("aria-pressed", "false");
  button.setAttribute("aria-pressed", "true");
  connect();
};
$("#filter").onchange = filterTargets;
$("#search").oninput = filterTargets;
window.addEventListener("hashchange", route);
new ResizeObserver(renderChart).observe($("#plot"));
route();
connect();
