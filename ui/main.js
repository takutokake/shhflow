/* Shhflow settings UI. Plain JS on Tauri's global API — no build step. */
"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);

let settings = null;
let models = [];

/* ---------- load ---------- */

async function init() {
  settings = await invoke("get_settings");
  models = await invoke("list_models");

  $("hotkey").value = settings.hotkey;
  $("hotkey-mode").value = settings.hotkey_mode;
  $("language").value = settings.language;
  $("cleanup-mode").value = settings.cleanup_mode;
  $("output-style").value = settings.output_style;
  $("api-key").value = settings.anthropic_api_key;
  $("injection").value = settings.injection_method;

  renderModels();
  renderDictionary();
  renderApiKeyRow();
  refreshHistory();
  refreshState();
}

function renderModels() {
  const sel = $("model");
  sel.innerHTML = "";
  for (const m of models) {
    const opt = document.createElement("option");
    opt.value = m.name;
    opt.textContent = `${m.name} (${m.size})${m.downloaded ? " ✓" : ""}`;
    sel.appendChild(opt);
  }
  sel.value = settings.model;
  updateModelStatus();
}

function currentModel() {
  return models.find((m) => m.name === $("model").value);
}

function updateModelStatus() {
  const m = currentModel();
  if (!m) return;
  const status = $("model-status");
  const btn = $("download-btn");
  if (m.downloaded) {
    status.textContent = "Downloaded and ready.";
    status.className = "hint ok";
    btn.classList.add("hidden");
  } else {
    status.textContent = `Not downloaded yet (${m.size}).`;
    status.className = "hint";
    btn.classList.remove("hidden");
  }
}

function renderApiKeyRow() {
  $("api-key-row").style.display = $("cleanup-mode").value === "llm" ? "" : "none";
}

/* ---------- dictionary ---------- */

function renderDictionary() {
  const list = $("dict-list");
  list.innerHTML = "";
  if (!settings.dictionary.length) {
    const li = document.createElement("li");
    li.className = "empty";
    li.textContent = "No custom words yet.";
    list.appendChild(li);
    return;
  }
  settings.dictionary.forEach((word, i) => {
    const li = document.createElement("li");
    const span = document.createElement("span");
    span.textContent = word;
    const btn = document.createElement("button");
    btn.className = "danger-link";
    btn.textContent = "×";
    btn.title = `Remove "${word}"`;
    btn.addEventListener("click", () => {
      settings.dictionary.splice(i, 1);
      renderDictionary();
    });
    li.append(span, btn);
    list.appendChild(li);
  });
}

function addDictWord() {
  const input = $("dict-input");
  const word = input.value.trim();
  if (!word) return;
  if (!settings.dictionary.some((w) => w.toLowerCase() === word.toLowerCase())) {
    settings.dictionary.push(word);
    renderDictionary();
  }
  input.value = "";
  input.focus();
}

/* ---------- history + state ---------- */

async function refreshHistory() {
  const items = await invoke("get_history");
  const list = $("history");
  list.innerHTML = "";
  if (!items.length) {
    const li = document.createElement("li");
    li.className = "empty";
    li.textContent = "Nothing yet — hold your hotkey and speak.";
    list.appendChild(li);
    return;
  }
  for (const r of items.slice().reverse()) {
    const li = document.createElement("li");
    const text = document.createElement("p");
    text.className = "text";
    text.textContent = r.cleaned || r.raw || "(empty)";
    const meta = document.createElement("p");
    meta.className = "meta";
    meta.textContent = `STT ${r.stt_ms}ms · cleanup ${r.cleanup_ms}ms · total ${r.total_ms}ms`;
    if (r.error) {
      const err = document.createElement("span");
      err.className = "err";
      err.textContent = ` · ${r.error}`;
      meta.appendChild(err);
    }
    li.append(text, meta);
    list.appendChild(li);
  }
}

const PILL = {
  idle: ["Idle", "pill idle"],
  recording: ["● Recording", "pill recording"],
  processing: ["Processing…", "pill processing"],
};

function setPill(state, detail) {
  const [label, cls] = PILL[state] || PILL.idle;
  const pill = $("status-pill");
  pill.textContent = detail && state === "idle" && detail !== "Idle" ? detail : label;
  pill.className = cls;
}

async function refreshState() {
  setPill(await invoke("get_state"), "");
}

/* ---------- save ---------- */

async function save() {
  const status = $("save-status");
  const hotkey = $("hotkey").value.trim();
  try {
    await invoke("validate_hotkey", { hotkey });
    $("hotkey").classList.remove("invalid");
  } catch (e) {
    $("hotkey").classList.add("invalid");
    status.textContent = `Invalid hotkey: ${e}`;
    status.className = "hint error";
    return;
  }

  settings.hotkey = hotkey;
  settings.hotkey_mode = $("hotkey-mode").value;
  settings.language = $("language").value;
  settings.model = $("model").value;
  settings.cleanup_mode = $("cleanup-mode").value;
  settings.output_style = $("output-style").value;
  settings.anthropic_api_key = $("api-key").value.trim();
  settings.injection_method = $("injection").value;

  try {
    await invoke("save_settings", { newSettings: settings });
    status.textContent = "Saved ✓";
    status.className = "hint ok";
    setTimeout(() => (status.textContent = ""), 2500);
  } catch (e) {
    status.textContent = `Save failed: ${e}`;
    status.className = "hint error";
  }
}

/* ---------- model download ---------- */

async function downloadModel() {
  const m = currentModel();
  if (!m || m.downloaded) return;
  const btn = $("download-btn");
  btn.disabled = true;
  btn.textContent = "Downloading…";
  $("dl-progress").classList.remove("hidden");
  try {
    await invoke("download_model", { model: m.name });
    models = await invoke("list_models");
    renderModels();
  } catch (e) {
    $("model-status").textContent = `Download failed: ${e}`;
    $("model-status").className = "hint error";
  } finally {
    btn.disabled = false;
    btn.textContent = "Download model";
    $("dl-progress").classList.add("hidden");
    $("dl-bar").style.width = "0%";
  }
}

/* ---------- events ---------- */

listen("shhflow://state", (e) => setPill(e.payload.state, e.payload.detail));
listen("shhflow://result", () => refreshHistory());
listen("shhflow://download-progress", (e) => {
  const { done, total } = e.payload;
  if (total > 0) $("dl-bar").style.width = `${Math.round((done / total) * 100)}%`;
});

$("save-btn").addEventListener("click", save);
$("download-btn").addEventListener("click", downloadModel);
$("model").addEventListener("change", updateModelStatus);
$("cleanup-mode").addEventListener("change", renderApiKeyRow);
$("dict-add-btn").addEventListener("click", addDictWord);
$("dict-input").addEventListener("keydown", (e) => {
  if (e.key === "Enter") addDictWord();
});

init().catch((e) => {
  document.body.insertAdjacentHTML(
    "afterbegin",
    `<p style="color:#c0392b;padding:12px 22px">Failed to load settings: ${e}</p>`
  );
});
