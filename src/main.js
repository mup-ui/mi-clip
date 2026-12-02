const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const dialog = window.__TAURI__.dialog;
const opener = window.__TAURI__.opener;

let settings = null;
let dirty = false;
let devices = { inputs: [], outputs: [], platform: "" };
let monitors = [];
let windows = [];
let listeningHotkey = false;
let systemDark = window.matchMedia("(prefers-color-scheme: dark)");

const $ = (id) => document.getElementById(id);

const fields = {
  buffer_secs: { el: "buffer-secs", type: "num" },
  max_clip_secs: { el: "max-clip", type: "num" },
  save_dir: { el: "save-dir", type: "str" },
  filename_pattern: { el: "filename", type: "str" },
  capture_mode: { el: "capture-mode", type: "str" },
  monitor_index: { el: "monitor", type: "num" },
  specific_window_title: { el: "window", type: "str" },
  fps: { el: "fps", type: "num" },
  crf: { el: "quality", type: "num" },
  scale_percent: { el: "scale", type: "num" },
  draw_mouse: { el: "mouse", type: "bool" },
  hardware_encode: { el: "hw", type: "bool" },
  system_audio: { el: "sys-audio", type: "bool" },
  system_device: { el: "sys-device", type: "str" },
  mic_audio: { el: "mic-audio", type: "bool" },
  mic_device: { el: "mic-device", type: "str" },
  app_audio_process: { el: "app-audio", type: "str" },
  audio_bitrate_kbps: { el: "a-bitrate", type: "num" },
  separate_audio_tracks: { el: "sep-tracks", type: "bool" },
  hotkey: { el: "hotkey", type: "str" },
  trigger_mode: { el: "trigger", type: "str" },
  sound_enabled: { el: "snd-enabled", type: "bool" },
  sound_volume: { el: "snd-volume", type: "pct" },
  sound_path: { el: "snd-path", type: "str" },
  notify_on_app_switch: { el: "notify-switch", type: "bool" },
  precise_trim: { el: "precise", type: "bool" },
  segment_secs: { el: "segment", type: "num" },
  ffmpeg_path: { el: "ffmpeg", type: "str" },
  reduce_motion: { el: "reduce-motion", type: "bool" },
  disable_gpu: { el: "disable-gpu", type: "bool" },
};

function toast(msg, path, isError) {
  const el = document.createElement("div");
  el.className = "toast" + (isError ? " err" : "");
  const line = document.createElement("div");
  line.textContent = msg;
  el.appendChild(line);
  if (path) {
    const p = document.createElement("div");
    p.className = "path";
    p.textContent = path;
    el.appendChild(p);
  }
  $("toast-holder").appendChild(el);
  setTimeout(() => {
    el.classList.add("leaving");
    setTimeout(() => el.remove(), 250);
  }, 4200);
}

function markDirty() {
  if (!settings) return;
  dirty = true;
  $("save").disabled = false;
}

function setField(key, value) {
  const f = fields[key];
  if (!f) return;
  const el = $(f.el);
  if (f.type === "bool") el.checked = !!value;
  else if (f.type === "pct") el.value = Math.round(value * 100);
  else el.value = value ?? "";
}

function readField(key) {
  const f = fields[key];
  const el = $(f.el);
  if (f.type === "bool") return el.checked;
  if (f.type === "pct") return Number(el.value) / 100;
  if (f.type === "num") return Number(el.value) || 0;
  return el.value.trim();
}

function prettyHotkey(spec) {
  return (spec || "")
    .split("+")
    .map((t) => {
      if (t.startsWith("Key") && t.length === 4) return t.slice(3);
      if (t.startsWith("Digit") && t.length === 6) return t.slice(5);
      return t;
    })
    .join(" + ")
    .toUpperCase();
}

function resolvedTheme() {
  const mode = settings?.theme || "dark";
  if (mode === "system") return systemDark.matches ? "dark" : "light";
  return mode;
}

function applyAppearance() {
  const resolved = resolvedTheme();
  document.body.dataset.theme = resolved;
  document.body.dataset.mode = resolved;
  document.body.dataset.accent = settings?.accent || "red";
  document.body.classList.toggle("reduce-motion", !!settings?.reduce_motion);

  const segVal = settings?.theme || "dark";
  document.querySelectorAll("#theme-seg button").forEach((b) => {
    b.classList.toggle("active", b.dataset.themeVal === segVal);
  });
  document.querySelectorAll("#accent-swatches .swatch").forEach((s) => {
    s.classList.toggle("active", s.dataset.accent === settings?.accent);
  });
}

function fillForm() {
  for (const key of Object.keys(fields)) setField(key, settings[key]);
  applyAppearance();
  $("hotkey-label").textContent = prettyHotkey(settings.hotkey);
  $("welcome-hotkey").textContent = prettyHotkey(settings.hotkey);
  updateCaptureRows();
  updateAudioRows();
  updateVolumeLabel();
  updateQualityLabel();
  updateBufferToggle();
}

function collectForm() {
  for (const key of Object.keys(fields)) settings[key] = readField(key);
}

function updateCaptureRows() {
  const mode = $("capture-mode").value;
  $("row-monitor").classList.toggle("hidden", mode !== "monitor");
  $("row-window").classList.toggle("hidden", mode !== "specificwindow");
  $("window-hint").classList.toggle("hidden", devices.platform === "windows");
}

function updateAudioRows() {
  $("row-mic-device").classList.toggle("hidden", !$("mic-audio").checked);
  const showSys = $("sys-audio").checked;
  $("row-sys-device").classList.toggle("hidden", !showSys);
  if (devices.platform === "macos") {
    $("sys-hint").textContent =
      "On macOS, system sound needs a loopback device like BlackHole. Pick it here after installing.";
  } else {
    $("sys-hint").textContent = "Records the sound your PC plays.";
  }
  $("app-audio-hint").textContent = devices.platform === "windows"
    ? "Windows only. Records only the sound of that app."
    : "Per-app audio focus is only available on Windows.";
  $("app-audio").disabled = devices.platform !== "windows";
}

function updateVolumeLabel() {
  $("snd-volume-label").textContent = $("snd-volume").value + "%";
}

function updateQualityLabel() {
  const v = Number($("quality").value);
  let label;
  if (v <= 18) label = "high";
  else if (v <= 23) label = "balanced";
  else if (v <= 28) label = "small files";
  else label = "lowest";
  $("quality-label").textContent = `${v} (${label})`;
}

function updateBufferToggle() {
  const btn = $("buffer-toggle");
  const on = settings.buffer_enabled;
  btn.textContent = on ? "Recording" : "Paused";
  btn.classList.toggle("on", on);
  btn.classList.toggle("off", !on);
}

async function loadLists() {
  devices = await invoke("list_audio_devices");
  monitors = await invoke("list_monitors");
  windows = await invoke("list_windows");

  const monitorSel = $("monitor");
  monitorSel.innerHTML = "";
  monitors.forEach((m, i) => {
    const o = document.createElement("option");
    o.value = i;
    o.textContent = m.name ? `${m.name} (${m.width}x${m.height})` : `Monitor ${i + 1}`;
    monitorSel.appendChild(o);
  });

  const winSel = $("window");
  winSel.innerHTML = "";
  windows.forEach((w) => {
    const o = document.createElement("option");
    o.value = w.title;
    o.textContent = `${w.app}: ${w.title}`.slice(0, 80);
    winSel.appendChild(o);
  });

  const micSel = $("mic-device");
  micSel.innerHTML = '<option value="">Default</option>';
  devices.inputs.forEach((n) => {
    const o = document.createElement("option");
    o.value = n;
    o.textContent = n;
    micSel.appendChild(o);
  });

  const sysSel = $("sys-device");
  sysSel.innerHTML = '<option value="">Default</option>';
  const sysOptions = devices.platform === "windows" ? devices.outputs : devices.inputs;
  sysOptions.forEach((n) => {
    const o = document.createElement("option");
    o.value = n;
    o.textContent = n;
    sysSel.appendChild(o);
  });

  renderWatchList();
}

function renderWatchList() {
  const holder = $("watch-list");
  holder.innerHTML = "";
  if (!windows.length) {
    const e = document.createElement("div");
    e.className = "empty";
    e.textContent = "No apps detected yet. Refresh in a moment.";
    holder.appendChild(e);
    return;
  }
  const seen = new Set();
  let i = 0;
  windows.forEach((w) => {
    const key = w.app.toLowerCase();
    if (!w.app || seen.has(key)) return;
    seen.add(key);
    const watched = settings.watched_apps.find((a) => a.name.toLowerCase() === key);
    const row = document.createElement("label");
    row.className = "app-row";
    row.style.animationDelay = Math.min(i * 30, 240) + "ms";
    i++;
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = !!watched?.focus_capture;
    cb.addEventListener("change", () => {
      settings.watched_apps = settings.watched_apps.filter(
        (a) => a.name.toLowerCase() !== key
      );
      if (cb.checked) {
        settings.watched_apps.push({ name: w.app, focus_capture: true });
      }
      markDirty();
    });
    const name = document.createElement("span");
    name.className = "name";
    name.textContent = w.app;
    const title = document.createElement("span");
    title.className = "title";
    title.textContent = w.title;
    row.appendChild(cb);
    row.appendChild(name);
    row.appendChild(title);
    holder.appendChild(row);
  });
}

async function refreshStatus() {
  try {
    const s = await invoke("get_status");
    const dot = $("status-dot");
    dot.classList.remove("warn", "err");
    dot.classList.toggle("live", s.buffering);
    let text;
    if (!s.ffmpeg_found) {
      dot.classList.add("err");
      text = "ffmpeg not found";
    } else if (s.error) {
      dot.classList.add("warn");
      text = s.error;
    } else if (s.buffering) {
      text = `ready, ${Math.round(s.available_secs)}s buffered`;
    } else if (settings && !settings.buffer_enabled) {
      text = "buffer paused";
      dot.classList.add("warn");
    } else {
      text = "starting buffer";
    }
    if (s.current_app && !s.error && s.ffmpeg_found) text += ` | ${s.current_app}`;
    $("status-text").textContent = text;
    $("ffmpeg-hint").textContent = s.ffmpeg_found
      ? ""
      : "ffmpeg was not found. Bundle it with a release build or install ffmpeg.";
  } catch (e) {
    $("status-text").textContent = String(e);
  }
}

function startHotkeyCapture() {
  if (listeningHotkey) return;
  listeningHotkey = true;
  $("hotkey-box").classList.add("listening");
  $("hotkey-label").textContent = "press keys";
}

function stopHotkeyCapture(cancelled) {
  listeningHotkey = false;
  $("hotkey-box").classList.remove("listening");
  if (cancelled) {
    $("hotkey-label").textContent = prettyHotkey($("hotkey").value || settings.hotkey);
  }
}

function hotkeyFromEvent(e) {
  const parts = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.shiftKey) parts.push("Shift");
  if (e.altKey) parts.push("Alt");
  if (e.metaKey) parts.push("Super");
  const mods = ["ControlLeft", "ControlRight", "ShiftLeft", "ShiftRight", "AltLeft", "AltRight", "MetaLeft", "MetaRight"];
  if (mods.includes(e.code)) return null;
  if (e.code.startsWith("Key") || e.code.startsWith("Digit") ||
      e.code.startsWith("F") || ["Space", "Tab", "Backquote", "Minus", "Equal",
      "BracketLeft", "BracketRight", "Semicolon", "Quote", "Comma", "Period",
      "Slash", "Backslash", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(e.code)) {
    parts.push(e.code);
  } else if (/^[A-Z0-9]$/.test(e.key.toUpperCase()) && e.key.length === 1) {
    const up = e.key.toUpperCase();
    parts.push(/[0-9]/.test(up) ? "Digit" + up : "Key" + up);
  } else {
    return null;
  }
  return parts.join("+");
}

function wireEvents() {
  document.querySelectorAll(".nav").forEach((btn) => {
    btn.addEventListener("click", () => {
      document.querySelectorAll(".nav").forEach((b) => b.classList.remove("active"));
      document.querySelectorAll(".pane").forEach((p) => p.classList.remove("active"));
      btn.classList.add("active");
      const pane = $("pane-" + btn.dataset.pane);
      pane.classList.add("active");
      pane.querySelectorAll(".card").forEach((c) => {
        c.style.animation = "none";
        void c.offsetHeight;
        c.style.animation = "";
      });
    });
  });

  $("theme-btn").addEventListener("click", () => {
    const next = resolvedTheme() === "dark" ? "light" : "dark";
    settings.theme = next;
    applyAppearance();
    markDirty();
  });

  document.querySelectorAll("#theme-seg button").forEach((btn) => {
    btn.addEventListener("click", () => {
      settings.theme = btn.dataset.themeVal;
      applyAppearance();
      markDirty();
    });
  });

  document.querySelectorAll("#accent-swatches .swatch").forEach((btn) => {
    btn.addEventListener("click", () => {
      settings.accent = btn.dataset.accent;
      applyAppearance();
      markDirty();
    });
  });

  $("hotkey-box").addEventListener("click", () => {
    if (listeningHotkey) stopHotkeyCapture(true);
    else startHotkeyCapture();
  });

  window.addEventListener("keydown", (e) => {
    if (!listeningHotkey) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.code === "Escape") {
      stopHotkeyCapture(true);
      return;
    }
    const spec = hotkeyFromEvent(e);
    if (!spec) return;
    $("hotkey").value = spec;
    $("hotkey-label").textContent = prettyHotkey(spec);
    stopHotkeyCapture(false);
    markDirty();
  }, true);

  for (const key of Object.keys(fields)) {
    const f = fields[key];
    const el = $(f.el);
    el.addEventListener("change", markDirty);
    el.addEventListener("input", () => {
      if (f.type === "pct") updateVolumeLabel();
      if (key === "crf") updateQualityLabel();
      if (key === "capture_mode") updateCaptureRows();
      if (key === "mic_audio" || key === "system_audio") updateAudioRows();
      if (key === "hotkey") {
        $("hotkey-label").textContent = prettyHotkey(el.value);
        $("welcome-hotkey").textContent = prettyHotkey(el.value);
      }
      markDirty();
    });
  }

  $("save").addEventListener("click", async () => {
    collectForm();
    try {
      await invoke("set_settings", { settings });
      dirty = false;
      $("save").disabled = true;
      applyAppearance();
      toast("Settings saved");
    } catch (e) {
      toast(String(e), null, true);
    }
  });

  $("browse-dir").addEventListener("click", async () => {
    const picked = await dialog.open({ directory: true });
    if (picked) {
      $("save-dir").value = picked;
      markDirty();
    }
  });

  $("open-dir").addEventListener("click", () => {
    const dir = $("save-dir").value;
    if (dir) opener.openPath(dir);
  });

  $("browse-snd").addEventListener("click", async () => {
    const picked = await dialog.open({
      filters: [{ name: "Audio", extensions: ["wav", "mp3", "ogg", "flac"] }],
    });
    if (picked) {
      $("snd-path").value = picked;
      markDirty();
    }
  });

  $("test-snd").addEventListener("click", async () => {
    settings.sound_path = $("snd-path").value.trim();
    settings.sound_volume = Number($("snd-volume").value) / 100;
    try {
      await invoke("test_sound");
    } catch (e) {
      toast(String(e), null, true);
    }
  });

  $("clip-now").addEventListener("click", async () => {
    try {
      const path = await invoke("trigger_clip");
      toast("Clip saved", path);
    } catch (e) {
      toast(String(e), null, true);
    }
  });

  $("buffer-toggle").addEventListener("click", async () => {
    const on = !(settings.buffer_enabled ?? true);
    settings.buffer_enabled = on;
    try {
      await invoke("set_buffer_enabled", { enabled: on });
      updateBufferToggle();
    } catch (e) {
      toast(String(e), null, true);
    }
  });

  $("refresh-apps").addEventListener("click", async () => {
    windows = await invoke("list_windows");
    renderWatchList();
  });

  $("welcome-done").addEventListener("click", async () => {
    $("welcome").classList.add("hidden");
    settings.first_run_done = true;
    try {
      await invoke("set_settings", { settings });
      $("save").disabled = true;
      dirty = false;
    } catch (e) {
      toast(String(e), null, true);
    }
  });

  systemDark.addEventListener("change", () => {
    if (settings?.theme === "system") applyAppearance();
  });
}

async function main() {
  settings = await invoke("get_settings");
  applyAppearance();
  await loadLists();
  fillForm();
  wireEvents();
  await refreshStatus();
  setInterval(refreshStatus, 3000);

  await listen("clip-saved", (e) => {
    toast("Clip saved", e.payload.path);
  });

  await listen("foreground", (e) => {
    if ($("pane-apps").classList.contains("active")) {
      windows = [{ ...e.payload, is_focused: true }, ...windows.filter((w) => w.app !== e.payload.app)];
      renderWatchList();
    }
  });

  if (!settings.first_run_done) {
    $("welcome").classList.remove("hidden");
  }
  $("app").classList.remove("hidden");
}

main().catch((e) => toast(String(e), null, true));
