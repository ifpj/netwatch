const dialog = $("#editor");
const form = $("#config-form");
const field = (name) => form.elements.namedItem(name);
const defaultPorts = {
  TCP: 80,
  HTTP: 80,
  HTTPS: 443,
  HTTPHEAD: 80,
  HTTPSHEAD: 443,
  DNS: 53,
};
let config,
  etag,
  editing,
  deleting = false,
  toastTimer;
function toast(message) {
  clearTimeout(toastTimer);
  $("#toast").textContent = message;
  $("#toast").hidden = false;
  toastTimer = setTimeout(() => ($("#toast").hidden = true), 3200);
}
function newId() {
  return (
    globalThis.crypto.randomUUID?.() ||
    Array.from(crypto.getRandomValues(new Uint32Array(4))).join("-")
  );
}

async function openEditor(target) {
  if (dialog.open || $("#save").disabled) return;
  try {
    const response = await fetch("/api/config", { cache: "no-store" });
    if (!response.ok) throw Error("无法获取配置");
    const data = await response.json();
    if (dialog.open) return;
    config = data;
    etag = response.headers.get("etag");
    editing = target;
    deleting = false;
    $("#form-error").hidden = true;
    $("#confirm-delete").hidden = true;
    $("#hooks").replaceChildren();
    $("#reset-note").hidden = true;
    $("#save").textContent = "保存";
    $("#save").classList.remove("destructive");
    $("#settings-form").hidden = !!target;
    $("#target-form").hidden = !target;
    $("#delete").hidden = !target?.id;
    for (const input of form.querySelectorAll(
      "#target-form input, #target-form select",
    ))
      input.disabled = !target;
    field("retention").disabled = !!target;
    if (target) {
      if (
        target.id &&
        JSON.stringify(config.targets.find((t) => t.id === target.id)) !==
          JSON.stringify(target)
      ) {
        throw Error("目标已经变更，请刷新页面");
      }
      $("#dialog-title").textContent = target.id ? "编辑目标" : "添加目标";
      for (const key of ["name", "host", "protocol", "threshold", "port"])
        field(key).value =
          key === "threshold" ? Math.max(1, target[key]) : (target[key] ?? "");
      updateProtocol();
    } else {
      $("#dialog-title").textContent = "系统设置";
      field("retention").value = config.data_retention_days;
      field("alerts").checked = config.alert.enabled;
      config.alert.webhooks.forEach(addHook);
    }
    dialog.showModal();
    $("#dialog-body").scrollTop = 0;
    if (target) field("name").focus();
  } catch (e) {
    toast(e.message);
  }
}
function updateProtocol(change = false) {
  const protocol = field("protocol").value;
  const port = field("port");
  const fullUrl =
    protocol.startsWith("HTTP") && field("host").value.includes("://");
  port.disabled = protocol === "ICMP" || fullUrl;
  port.title = fullUrl ? "端口由完整 URL 指定" : "";
  port.placeholder = defaultPorts[protocol] ?? "无需端口";
  if (change) port.value = defaultPorts[protocol] ?? "";
  field("host").placeholder = protocol.startsWith("HTTP")
    ? "域名或完整 URL"
    : protocol === "DNS"
      ? "DNS 服务器 IP"
      : "IP 或域名";
  checkEndpoint();
}
function checkEndpoint() {
  if (editing?.id) {
    const t = readTarget();
    $("#reset-note").hidden =
      t.host === editing.host &&
      t.port === editing.port &&
      t.protocol === editing.protocol;
  }
}
function readTarget() {
  return {
    id: editing.id || newId(),
    name: field("name").value.trim(),
    host: field("host").value.trim(),
    protocol: field("protocol").value,
    port:
      field("protocol").value === "ICMP" || !field("port").value
        ? null
        : field("port").valueAsNumber,
    threshold: field("threshold").valueAsNumber,
  };
}
function addHook(hook) {
  const row = $("#hook-row").content.firstElementChild.cloneNode(true);
  paintIcons(row);
  row.dataset.id = hook?.id || newId();
  row.querySelector(".hook-name").value = hook?.name ?? "";
  row.querySelector(".url").value = hook?.url ?? "";
  row.querySelector(".template").value = hook?.template ?? "";
  row.querySelector(".priority").value = hook?.priority ?? 1;
  row.querySelector(".enabled").checked = hook?.enabled ?? true;
  const refresh = () => {
    row.querySelector("summary b").textContent =
      row.querySelector(".hook-name").value || "新 Webhook";
    row.querySelector("summary span").textContent = row.querySelector(
      ".enabled",
    ).checked
      ? "优先级 " + row.querySelector(".priority").value
      : "已关闭";
  };
  row.oninput = refresh;
  refresh();
  row.querySelector(".remove").onclick = () => row.remove();
  row.querySelector(".test").onclick = () => testHook(row);
  $("#hooks").append(row);
  if (!hook) {
    row.open = true;
    row.querySelector(".hook-name").focus();
  }
}
function readHook(row) {
  return {
    id: row.dataset.id,
    name: row.querySelector(".hook-name").value.trim(),
    url: row.querySelector(".url").value.trim(),
    template: row.querySelector(".template").value.trim() || null,
    priority: row.querySelector(".priority").valueAsNumber,
    enabled: row.querySelector(".enabled").checked,
  };
}

async function testHook(row) {
  if (!row.querySelector(".url").reportValidity()) return;
  const { url, template } = readHook(row);
  const button = row.querySelector(".test");
  const sample = {
    target: "Test Target",
    host: "127.0.0.1",
    status: "🟢 UP",
    timestamp: new Date().toLocaleString(),
    message: "This is a test message",
  };
  const vars = { ...sample, time: sample.timestamp };
  const interpolate = (s) =>
    s.replace(
      /\{\{(TARGET|HOST|STATUS|TIME|MESSAGE)\}\}/g,
      (_, key) => vars[key.toLowerCase()],
    );
  let payload = sample;
  if (template) {
    try {
      payload = JSON.parse(template, (_, value) =>
        typeof value === "string" ? interpolate(value) : value,
      );
    } catch {
      payload = { text: interpolate(template) };
    }
  }
  button.disabled = true;
  button.textContent = "测试中…";
  try {
    const res = await fetch(url, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
      signal: AbortSignal.timeout(8000),
    });
    button.textContent = res.ok ? "成功" : "失败 " + res.status;
  } catch {
    button.textContent = "请求失败";
  }
  setTimeout(() => {
    button.disabled = false;
    button.textContent = "测试";
  }, 3200);
}

form.addEventListener(
  "invalid",
  (e) => {
    const details = e.target.closest("details");
    if (details) details.open = true;
  },
  true,
);
form.onsubmit = async (e) => {
  e.preventDefault();
  if ($("#save").disabled) return;
  const next = structuredClone(config);
  $("#form-error").hidden = true;
  try {
    if (deleting)
      next.targets = next.targets.filter((t) => t.id !== editing.id);
    else if (editing) {
      const target = readTarget();
      if (!target.name || !target.host) throw Error("请填写目标名称和地址");
      if (editing.id)
        next.targets = next.targets.map((t) =>
          t.id === editing.id ? target : t,
        );
      else next.targets.push(target);
    } else {
      next.alert = {
        enabled: field("alerts").checked,
        webhooks: [...$("#hooks").children].map(readHook),
      };
      next.data_retention_days = field("retention").valueAsNumber;
    }
    $("#save").disabled = true;
    const response = await fetch("/api/config", {
      method: "POST",
      headers: { "Content-Type": "application/json", "If-Match": etag },
      body: JSON.stringify(next),
    });
    if (response.status === 422) throw Error("配置格式有误，请检查输入");
    const result = await response.json();
    if (!result.success) throw Error(result.error || "保存失败");
    if (editing && !editing.id) {
      $("#search").value = "";
      $("#filter").value = "all";
    }
    dialog.close();
    toast(deleting ? "目标已删除" : "已保存更改");
  } catch (err) {
    $("#form-error").textContent = err.message;
    $("#form-error").hidden = false;
    $("#form-error").scrollIntoView({ block: "nearest" });
  } finally {
    $("#save").disabled = false;
  }
};
$("#delete").onclick = () => {
  deleting = true;
  $("#target-form").hidden = $("#delete").hidden = true;
  $("#target-form")
    .querySelectorAll("input,select")
    .forEach((el) => (el.disabled = true));
  $("#confirm-delete").textContent =
    "将永久删除「" + editing.name + "」及其探测历史，确定继续吗？";
  $("#confirm-delete").hidden = false;
  $("#dialog-title").textContent = "删除目标";
  $("#save").classList.add("destructive");
  $("#save").textContent = "确认删除";
};
document
  .querySelectorAll("[data-close]")
  .forEach((b) => (b.onclick = () => dialog.close()));
field("protocol").onchange = () => updateProtocol(true);
field("host").oninput = () => updateProtocol();
field("port").oninput = checkEndpoint;
$("#add-hook").onclick = () => addHook();
$("#settings").onclick = () => openEditor(null);
$("#add").onclick = () =>
  openEditor({ name: "", host: "", port: 22, protocol: "TCP", threshold: 3 });
