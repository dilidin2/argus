const hasTauri = !!window.__TAURI__;
const invoke = hasTauri ? window.__TAURI__.core.invoke.bind(window.__TAURI__.core) : null;

const $ = (id) => document.getElementById(id);
const botsEl = $("bots");
const logEl = $("log");
const formEl = $("config-form");

let fleetData = [];
let currentBot = null;

/* ---------- identity ---------- */
const HUE = { phonema: 190, kairos: 258, visema: 320, melos: 42, logos: 150, lexis: 217, keryx: 8 };
const hueOf = (n) => HUE[n] ?? 258;
const GLYPH = {
  phonema: '<path d="M4 10v4M8 7.5v9M12 4.5v15M16 7.5v9M20 10v4"/>',
  kairos: '<path d="M6 3h12M6 21h12M8 3v3.5L12 11l4-4.5V3M8 21v-3.5L12 13l4 4.5V21"/>',
  visema: '<path d="M2.5 12S6 5.8 12 5.8 21.5 12 21.5 12 18 18.2 12 18.2 2.5 12 2.5 12Z"/><circle cx="12" cy="12" r="3"/>',
  melos: '<path d="M9.5 17.5V5.5l10-2v12"/><circle cx="7" cy="17.5" r="2.5"/><circle cx="17" cy="15.5" r="2.5"/>',
  logos: '<path d="M4 5.5h16V16H9l-5 4.5V5.5Z"/>',
  lexis: '<path d="M12 6.5C10 5 7.5 4.5 4 4.5v13c3.5 0 6 .5 8 2 2-1.5 4.5-2 8-2v-13c-3.5 0-6 .5-8 2ZM12 6.5v13"/>',
  keryx: '<path d="M3.5 10.5v3h3l8 5V5.5l-8 5h-3Z"/><path d="M18 9a5 5 0 0 1 0 6"/>',
};
const glyphSvg = (n) => `<svg viewBox="0 0 24 24" fill="none" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">${GLYPH[n] || ""}</svg>`;

const ENUMS = {
  level: ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"],
  language: ["it", "en"],
  bot_language: ["it", "en"],
  audio_format: ["mp3", "opus", "m4a", "flac", "wav"],
};

/* ---------- stars ---------- */
function makeStars() {
  const wrap = $("stars");
  const frag = document.createDocumentFragment();
  for (let i = 0; i < 70; i++) {
    const s = document.createElement("div");
    s.className = "star";
    const size = (Math.random() * 1.4 + 0.6).toFixed(2);
    s.style.width = size + "px";
    s.style.height = size + "px";
    s.style.left = (Math.random() * 100).toFixed(2) + "%";
    s.style.top = (Math.random() * 100).toFixed(2) + "%";
    s.style.setProperty("--tw", (Math.random() * 5 + 2.5).toFixed(2) + "s");
    s.style.animationDelay = "-" + (Math.random() * 6).toFixed(2) + "s";
    frag.appendChild(s);
  }
  wrap.appendChild(frag);
}

/* ---------- fleet / sidebar ---------- */
async function refreshFleet() {
  try {
    fleetData = hasTauri ? await invoke("list_fleet") : MOCK.fleet;
    renderSidebar();
    if (currentBot) syncHead();
  } catch (e) {
    botsEl.innerHTML = `<div class="cfg-empty">${esc(String(e))}</div>`;
  }
}

function renderSidebar() {
  botsEl.innerHTML = "";
  fleetData.forEach((b) => {
    const state = !b.installed ? "missing" : b.running ? "on" : "off";
    const item = document.createElement("button");
    item.className = "bot-item" + (currentBot === b.name ? " selected" : "");
    item.style.setProperty("--hue", hueOf(b.name));
    item.innerHTML = `
      <span class="glyph">${glyphSvg(b.name)}</span>
      <span class="bname">${b.name}</span>
      <span class="dot ${state}" title="${state}"></span>`;
    item.onclick = () => selectBot(b.name);
    botsEl.appendChild(item);
  });
}

function selectBot(name) {
  if (name === currentBot) return;
  const oldIdx = fleetData.findIndex((b) => b.name === currentBot);
  const newIdx = fleetData.findIndex((b) => b.name === name);
  currentBot = name;
  renderSidebar();
  const det = $("detail");
  det.classList.remove("slide-down", "slide-up");
  void det.offsetWidth; // reflow to restart animation
  det.classList.add(newIdx >= oldIdx ? "slide-down" : "slide-up");
  syncHead();
  loadConfig();
  loadLog();
}

function syncHead() {
  const b = fleetData.find((x) => x.name === currentBot);
  if (!b) return;
  const det = $("detail");
  det.style.setProperty("--hue", hueOf(b.name));
  $("detail-glyph").innerHTML = glyphSvg(b.name);
  $("detail-name").textContent = b.name;
  $("detail-sub").textContent = [b.channel, b.pid ? "pid " + b.pid : ""].filter(Boolean).join("  ·  ");
  const state = !b.installed ? "missing" : b.running ? "running" : "stopped";
  const pill = $("detail-state");
  pill.textContent = state;
  pill.className = "state " + state;
  const helpEl = $("detail-help");
  if (helpEl) {
    const steps = Array.isArray(b.help) ? b.help : [];
    const key = JSON.stringify(steps);
    if (key !== helpKey) {
      // rebuild only on change: replacing innerHTML would reset the open/closed state
      helpKey = key;
      helpEl.innerHTML = steps.length
        ? `<details><summary>how to use</summary><ol>${steps.map((s) => `<li>${esc(s)}</li>`).join("")}</ol></details>`
        : "";
    }
  }
  const rs = $("btn-runstop");
  rs.textContent = b.running ? "stop" : "start";
  rs.className = b.running ? "stop" : "start";
  rs.disabled = !b.installed;
  rs.onclick = async () => {
    rs.disabled = true;
    try { await invoke(b.running ? "stop_bot" : "start_bot", { name: b.name }); }
    finally { await refreshFleet(); }
  };
  const acctRow = $("acct-row");
  const acct = $("chk-botacct");
  if (acctRow && acct) {
    const supported = !!b.supports_bot_account;
    acctRow.style.display = supported ? "" : "none";
    acct.checked = !!b.use_bot_account;
    acct.disabled = !invoke || !supported;
    acct.onchange = async () => {
      acct.disabled = true;
      try { await invoke("set_use_bot_account", { name: b.name, value: acct.checked }); }
      finally { await refreshFleet(); }
    };
  }
  renderRelease(b);
}

/* ---------- release / install ---------- */
let updatesCache = null;
let helpKey = null;
async function renderRelease(b) {
  const el = $("detail-release");
  if (!el) return;
  if (!hasTauri) { el.innerHTML = ""; return; }
  if (updatesCache === null) {
    try { updatesCache = await invoke("check_updates"); } catch { updatesCache = []; }
  }
  const u = (updatesCache || []).find((x) => x.name === b.name) || {};
  const inst = u.installed || "none";
  const lat = u.latest || "?";
  el.innerHTML =
    `<span class="rel">installed v${esc(inst)} &rarr; latest v${esc(lat)}</span>` +
    (u.update_available ? `<button id="btn-install" class="start">install / update</button>` : "") +
    `<button id="btn-uninstall" class="ghost">uninstall</button>`;
  const bi = $("btn-install");
  if (bi) bi.onclick = async () => { bi.disabled = true; try { await invoke("install_bot", { name: b.name }); } finally { updatesCache = null; renderRelease(b); } };
  const bu = $("btn-uninstall");
  if (bu) bu.onclick = async () => { await invoke("uninstall_bot", { name: b.name }); updatesCache = null; renderRelease(b); };
}

/* ---------- config form ---------- */
let lastCfg = null;
const TEST_KINDS = {
  follow: "follow",
  subscribe: "sub",
  raid: "raid",
  cheer: "cheer",
  moderation: "ban",
  predictions: "prediction",
  redemptions: "redeem",
};
function testButton(alertKey) {
  const btn = document.createElement("button");
  btn.className = "ghost test-btn";
  btn.textContent = "test";
  btn.title = "Send a fake alert to the overlay";
  btn.onclick = async () => {
    const port = (lastCfg && lastCfg.port) || 3210;
    const kind = TEST_KINDS[alertKey] || alertKey;
    try {
      const r = await fetch(`http://127.0.0.1:${port}/test/${kind}`, { method: "POST" });
      btn.textContent = r.ok ? "sent" : "fail";
    } catch {
      btn.textContent = "fail";
    }
    setTimeout(() => { btn.textContent = "test"; }, 1500);
  };
  return btn;
}
function esc(s) { return String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;"); }
function humanize(k) { return k.replace(/([a-z0-9])([A-Z])/g, "$1 $2").replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase()); }

function leaves(obj, prefix, out) {
  for (const [k, v] of Object.entries(obj)) {
    const path = prefix.concat(k);
    if (v && typeof v === "object" && !Array.isArray(v)) leaves(v, path, out);
    else if (v === null || typeof v === "boolean" || typeof v === "number" || typeof v === "string") {
      out.push({ path, key: k, value: v, type: Array.isArray(v) ? "array" : typeof v });
    }
  }
  return out;
}

async function loadConfig() {
  if (!currentBot) return;
  let cfg;
  try {
    cfg = hasTauri ? await invoke("get_config", { name: currentBot }) : (MOCK.configs?.[currentBot] ?? null);
  } catch (e) {
    formEl.innerHTML = `<div class="cfg-empty">${esc(String(e))}</div>`;
    return;
  }
  if (!cfg || typeof cfg !== "object") {
    formEl.innerHTML = `<div class="cfg-empty">No editable config for this bot.</div>`;
    return;
  }
  renderConfig(cfg);
}

function controlFor(field, onChange) {
  const { key, value, type } = field;
  if (type === "boolean") {
    const row = document.createElement("div");
    row.className = "toggle-row";
    const label = document.createElement("label");
    label.textContent = humanize(key);
    // A <label> (not a <span>): wrapping the checkbox makes a click anywhere on
    // the switch toggle it natively. WebKitGTK (Tauri on Linux) does not expose
    // the full hit box of the opacity:0 checkbox, so relying on the input alone
    // left only a sliver clickable.
    const sw = document.createElement("label");
    sw.className = "switch";
    sw.innerHTML = `<input type="checkbox" ${value ? "checked" : ""}><span class="track"></span><span class="thumb"></span>`;
    sw.querySelector("input").onchange = (e) => onChange(e.target.checked);
    const right = document.createElement("span");
    right.className = "row-right";
    right.append(sw);
    if (field.path[0] === "alerts") right.append(testButton(field.key));
    row.append(label, right);
    return row;
  }
  const wrap = document.createElement("div");
  wrap.className = "field";
  const lab = document.createElement("label");
  lab.textContent = humanize(key);
  wrap.appendChild(lab);
  let input;
  if (ENUMS[key]) {
    input = document.createElement("select");
    for (const opt of ENUMS[key]) {
      const o = document.createElement("option");
      o.value = opt; o.textContent = opt;
      if (String(opt) === String(value)) o.selected = true;
      input.appendChild(o);
    }
    input.onchange = () => onChange(input.value);
  } else if (type === "number") {
    input = document.createElement("input");
    input.type = "number";
    input.value = value;
    input.onchange = () => onChange(Number(input.value));
  } else if (String(value).length > 60) {
    input = document.createElement("textarea");
    input.value = value;
    input.onchange = () => onChange(input.value);
  } else {
    input = document.createElement("input");
    input.type = "text";
    input.value = value;
    input.onchange = () => onChange(input.value);
  }
  wrap.appendChild(input);
  return wrap;
}

function renderConfig(cfg) {
  lastCfg = cfg;
  formEl.innerHTML = "";
  for (const [sectionKey, sectionVal] of Object.entries(cfg)) {
    const section = document.createElement("div");
    section.className = "cfg-section";
    const fields = [];
    if (sectionVal && typeof sectionVal === "object" && !Array.isArray(sectionVal)) {
      leaves(sectionVal, [sectionKey], fields);
    } else {
      leaves({ [sectionKey]: sectionVal }, [], fields);
    }
    if (!fields.length) continue;
    const h = document.createElement("h3");
    h.textContent = humanize(sectionKey);
    section.appendChild(h);
    for (const f of fields) {
      section.appendChild(controlFor(f, (val) => saveField(f.path, val)));
    }
    formEl.appendChild(section);
  }
  if (!formEl.children.length) formEl.innerHTML = `<div class="cfg-empty">Nothing editable.</div>`;
}

async function saveField(path, value) {
  if (!hasTauri) return;
  try {
    await invoke("set_config", { name: currentBot, path, value });
  } catch (e) {
    console.error("save failed", e);
  }
}

/* ---------- logs ---------- */
async function loadLog() {
  if (!currentBot) return;
  try {
    const text = hasTauri
      ? await invoke("read_bot_log", { name: currentBot, tail: 300 })
      : MOCK.logs[currentBot] || "(empty)";
    logEl.textContent = text || "(empty)";
    if ($("autoscroll").checked) logEl.scrollTop = logEl.scrollHeight;
  } catch (e) {
    logEl.textContent = "error: " + e;
  }
}

/* ---------- mock ---------- */
const MOCK = {
  fleet: [
    { name: "phonema", channel: "phonema_", running: true, pid: 42101, installed: true, use_bot_account: false, supports_bot_account: false },
    { name: "kairos", channel: "spellingbees", running: true, pid: 42102, installed: true, use_bot_account: false, supports_bot_account: true },
    { name: "visema", channel: "spellacervi", running: false, pid: null, installed: true, use_bot_account: false, supports_bot_account: true },
    { name: "melos", channel: "spellacervi", running: true, pid: 42103, installed: true, use_bot_account: false, supports_bot_account: false },
    { name: "logos", channel: "", running: false, pid: null, installed: false, use_bot_account: false, supports_bot_account: false },
    { name: "lexis", channel: "spellacervi", running: true, pid: 42104, installed: true, use_bot_account: true, supports_bot_account: true },
  ],
  logs: {
    melos: "[melos] eventsub connected\n[melos] !song request from 'lofi_cat'\n[melos] playing: lofi beats",
    lexis: "[lexis] joined #spellacervi\n[lexis] llm response in 812ms",
  },
  configs: {
    melos: { song: { max_duration_seconds: 900, audio_quality: 192, audio_format: "mp3" }, vote: { required_count: 3 }, logging: { level: "INFO" } },
    lexis: { bot: { commandPrefix: "!bot", userCooldownMs: 15000, systemPromptFile: "friendly", autonomy: { enabled: true } }, llm: { temperature: 0.7, model: "gemma" } },
  },
  auth: [
    { account: "broadcaster", logged_in: true, user_login: "spellacervi", scopes: ["channel:read:redemptions", "channel:manage:redemptions", "user:read:chat"], expires_at: 0, stale: false },
    { account: "bot", logged_in: false, user_login: "", scopes: [], expires_at: 0, stale: false },
  ],
};

/* ---------- boot ---------- */
makeStars();
refreshFleet().then(() => {
  const first = fleetData.find((b) => b.running) || fleetData[0];
  if (first) selectBot(first.name);
});
setInterval(refreshFleet, 3000);
setInterval(() => { if ($("autoscroll").checked) loadLog(); }, 2500);

/* ---------- auth panel ---------- */
const modal = $("auth-modal");
let pendingLogin = null;
let authPollTimer = null;

function stopPolling() { if (authPollTimer) { clearInterval(authPollTimer); authPollTimer = null; } }

$("btn-auth").onclick = () => { modal.hidden = false; renderAuth(); };
$("auth-close").onclick = () => { modal.hidden = true; stopPolling(); };

async function getStatus() { return hasTauri ? await invoke("auth_status") : MOCK.auth; }

async function renderAuth() {
  const list = await getStatus();
  const body = $("auth-body");
  body.innerHTML = "";
  for (const a of list) {
    const isPending = pendingLogin && pendingLogin.account === a.account;
    const card = document.createElement("div");
    card.className = "auth-acct";
    const pill = !a.logged_in && !isPending ? "missing" : isPending ? "stopped" : a.stale ? "stopped" : "running";
    const pillTxt = isPending ? "pending" : !a.logged_in ? "none" : a.stale ? "stale" : "ok";
    card.innerHTML = `
      <div class="row1">
        <span class="acct-name">${a.account}</span>
        ${a.logged_in ? `<span class="acct-user">@${esc(a.user_login || "?")}</span>` : `<span class="acct-meta">not logged in</span>`}
        <span class="state ${pill}" style="margin-left:auto">${pillTxt}</span>
      </div>
      ${a.scopes.length ? `<div class="scopes">${a.scopes.map((s) => `<span class="scope-chip">${esc(s)}</span>`).join("")}</div>` : ""}
      <div class="auth-actions"></div>`;
    if (isPending) {
      const dev = document.createElement("div");
      dev.className = "devcode";
      dev.innerHTML = `<span class="url">open ${esc(pendingLogin.url)} and enter the code</span><span class="code">${esc(pendingLogin.code)}</span><span class="waiting">waiting for authorization…</span>`;
      card.querySelector(".auth-actions").before(dev);
    }
    const actions = card.querySelector(".auth-actions");
    const loginBtn = document.createElement("button");
    loginBtn.textContent = "login";
    loginBtn.disabled = !!isPending;
    loginBtn.onclick = () => startLogin(a.account);
    const logoutBtn = document.createElement("button");
    logoutBtn.textContent = "logout";
    logoutBtn.className = "stop";
    logoutBtn.disabled = !a.logged_in && !isPending;
    logoutBtn.onclick = () => doLogout(a.account);
    actions.append(loginBtn, logoutBtn);
    body.appendChild(card);
  }
}

async function startLogin(account) {
  try {
    const r = hasTauri
      ? await invoke("auth_login", { account })
      : { user_code: "ABCD-EFGH", verification_uri: "https://www.twitch.tv/activate" };
    pendingLogin = { account, code: r.user_code, url: r.verification_uri };
    renderAuth();
    stopPolling();
    authPollTimer = setInterval(async () => {
      const res = hasTauri ? await invoke("auth_poll", { account }) : { status: "ok", user_login: "mock" };
      if (res.status === "ok" || res.status === "expired") {
        pendingLogin = null;
        stopPolling();
        renderAuth();
      }
    }, 4000);
  } catch (e) {
    console.error(e);
  }
}

async function doLogout(account) {
  if (hasTauri) await invoke("auth_logout", { account });
  renderAuth();
}