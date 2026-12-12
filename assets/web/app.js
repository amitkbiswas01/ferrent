"use strict";
// Ferrent web UI. Plain JavaScript, no build step.
// Torrent names and file names come from strangers: they are only ever set
// with textContent, never as HTML.

const $ = (id) => document.getElementById(id);
const HDR = { "X-Requested-By": "web-ui" };
const POLL_MS = 2000;

let rows = [];
let filter = "all";
let removing = null;

// ---------- theme ----------
// "auto" follows the system (prefers-color-scheme); the button cycles
// auto, light, dark and remembers the choice in this browser.

const THEMES = ["auto", "light", "dark"];
const THEME_LABEL = { auto: "◐ Auto", light: "○ Light", dark: "● Dark" };
const THEME_TITLE = {
  auto: "Theme: follow the system",
  light: "Theme: light",
  dark: "Theme: dark",
};

function savedTheme() {
  try {
    const t = localStorage.getItem("ferrent-theme");
    return THEMES.includes(t) ? t : "auto";
  } catch {
    return "auto";
  }
}

let theme = savedTheme();

function applyTheme() {
  if (theme === "auto") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = theme;
  const b = $("theme");
  b.textContent = THEME_LABEL[theme];
  b.title = THEME_TITLE[theme] + " (click to change)";
}
applyTheme();

// ---------- formatting ----------

function fmtSize(b) {
  const u = ["B", "KiB", "MiB", "GiB", "TiB"];
  let i = 0;
  while (b >= 1024 && i < u.length - 1) { b /= 1024; i++; }
  return (i === 0 ? b : b.toFixed(b >= 100 ? 0 : 1)) + " " + u[i];
}
const fmtSpeed = (b) => fmtSize(b || 0) + "/s";
function fmtEta(s) {
  if (s == null) return "";
  const d = Math.floor(s / 86400), h = Math.floor(s % 86400 / 3600), m = Math.floor(s % 3600 / 60);
  return d ? `${d}d ${h}h` : h ? `${h}h ${m}m` : m ? `${m}m ${s % 60}s` : `${s}s`;
}
const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
const fmtRatio = (r) => (r == null ? "∞" : r.toFixed(2));
const fmtPct = (p) => (p >= 1 ? "100%" : (Math.floor(p * 1000) / 10).toFixed(1) + "%");
const fmtDate = (t) => (t ? new Date(t * 1000).toLocaleString() : "");

const LABELS = {
  metadata: "Fetching metadata", checking: "Checking", downloading: "Downloading",
  seeding: "Seeding", queued: "Queued", stopped: "Stopped", finished: "Finished", error: "Error",
};

const FILTERS = [
  ["all", "All", () => true],
  ["active", "Active", (r) => r.down_bps > 0 || r.up_bps > 0 || ["metadata", "checking"].includes(r.status)],
  ["downloading", "Downloading", (r) => ["downloading", "queued", "metadata", "checking"].includes(r.status)],
  ["seeding", "Seeding", (r) => r.status === "seeding"],
  ["stopped", "Stopped", (r) => ["stopped", "finished"].includes(r.status)],
  ["error", "Errors", (r) => r.status === "error"],
];

// ---------- helpers ----------

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
}
function btn(label, fn, opts = {}) {
  const b = el("button", opts.cls, label);
  b.type = "button";
  if (opts.title) { b.title = opts.title; b.setAttribute("aria-label", opts.title); }
  b.addEventListener("click", (ev) => { ev.stopPropagation(); fn(ev); });
  return b;
}

const ICONS = {
  play: "M4.5 2.8v10.4l8.6-5.2z",
  pause: "M4 3h2.6v10H4zM9.4 3H12v10H9.4z",
  more: "M3.6 5.6 8 10l4.4-4.4 1 1L8 12 2.6 6.6z",
  remove: "M4.2 3.2 8 7l3.8-3.8 1 1L9 8l3.8 3.8-1 1L8 9l-3.8 3.8-1-1L7 8 3.2 4.2z",
};
function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("width", "14");
  svg.setAttribute("height", "14");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", ICONS[name]);
  path.setAttribute("fill", "currentColor");
  svg.append(path);
  return svg;
}

function toast(text) {
  const t = $("toast");
  t.textContent = text;
  t.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => (t.hidden = true), 4000);
}

async function api(path, body, raw) {
  const opts = body === undefined ? {} : {
    method: "POST",
    headers: { ...HDR, "Content-Type": raw ? "application/x-bittorrent" : "application/json" },
    body: raw ? body : JSON.stringify(body),
  };
  const r = await fetch(path, opts);
  const j = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(j.error || r.statusText || "request failed");
  return j;
}
const act = (ids, action) =>
  api("/api/torrents/action", { ids, action }).then(refresh).catch((e) => toast(e.message));

const isStopped = (r) => ["stopped", "finished", "queued", "error"].includes(r.status);
const keyOf = (r) => r.info_hash || "pending:" + r.name;

async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    toast("Copied");
  } catch {
    // The clipboard API needs a secure context (https or localhost).
    window.prompt("Copy this:", text);
  }
}

// ---------- filters ----------

function buildFilters() {
  const box = $("filters");
  for (const [id, label] of FILTERS) {
    const b = btn("", () => { filter = id; render(); });
    b.dataset.f = id;
    b.setAttribute("role", "tab");
    b.append(el("span", null, label), el("span", "n"));
    box.append(b);
  }
}

function updateFilters() {
  for (const b of $("filters").children) {
    const [, , test] = FILTERS.find((f) => f[0] === b.dataset.f);
    b.querySelector(".n").textContent = rows.filter(test).length;
    b.setAttribute("aria-selected", String(b.dataset.f === filter));
  }
}

// ---------- torrent rows ----------
// Rows are kept per torrent and updated in place, so a click is never lost
// to a refresh that replaced the button under the pointer. Each row ends in
// its progress rule, which also separates it from the next row.

const cards = new Map();

function makeCard() {
  const c = { root: el("article", "t"), tab: "files" };
  const head = el("div", "head");
  c.name = el("div", "name");
  c.name.addEventListener("click", () => toggleDetails(c));
  c.pct = el("div", "pct");
  c.acts = el("div", "acts");
  c.toggle = btn("", () => act([c.row.id], isStopped(c.row) ? "start" : "stop"), { cls: "icon" });
  c.more = btn("", () => toggleDetails(c), { cls: "icon more", title: "Show details" });
  c.more.append(icon("more"));
  c.more.setAttribute("aria-expanded", "false");
  c.remove = btn("", () => askRemove(c.row), { cls: "icon", title: "Remove" });
  c.remove.append(icon("remove"));
  c.acts.append(c.toggle, c.more, c.remove);
  c.bar = el("div", "progress");
  c.fill = el("div");
  c.bar.append(c.fill);
  c.bar.setAttribute("role", "progressbar");
  c.bar.setAttribute("aria-valuemin", "0");
  c.bar.setAttribute("aria-valuemax", "100");
  c.meta = el("div", "meta");
  c.err = el("div", "errtext");
  head.append(c.name, c.pct, c.acts, c.meta, c.err);
  c.details = el("section", "details");
  c.details.hidden = true;
  c.root.append(head, c.bar, c.details);
  return c;
}

function updateCard(c, r) {
  c.row = r;
  c.name.textContent = r.name;
  c.acts.style.visibility = r.id == null ? "hidden" : "visible";
  const stopped = isStopped(r);
  if (c.toggle.dataset.icon !== String(stopped)) {
    c.toggle.dataset.icon = String(stopped);
    c.toggle.replaceChildren(icon(stopped ? "play" : "pause"));
  }
  c.toggle.title = stopped ? "Start" : "Stop";
  c.toggle.setAttribute("aria-label", c.toggle.title);
  c.bar.className = "progress " + r.status;
  c.fill.style.width = (r.progress * 100).toFixed(1) + "%";
  c.bar.setAttribute("aria-valuenow", (r.progress * 100).toFixed(0));
  c.bar.setAttribute("aria-label", `${r.name}: ${fmtPct(r.progress)}`);
  c.pct.textContent = r.id == null ? "" : fmtPct(r.progress);

  const parts = [[LABELS[r.status] || r.status, "status " + r.status]];
  parts.push([r.progress >= 1 ? fmtSize(r.total_bytes) : `${fmtSize(r.have_bytes)} of ${fmtSize(r.total_bytes)}`]);
  if (r.down_bps) parts.push(["↓ " + fmtSpeed(r.down_bps)]);
  if (r.up_bps) parts.push(["↑ " + fmtSpeed(r.up_bps)]);
  if (r.eta_secs != null && r.status === "downloading") parts.push([fmtEta(r.eta_secs) + " left"]);
  if (r.peers) parts.push([`${plural(r.peers, "peer")}, ${plural(r.seeds, "seed")}`]);
  if (r.status === "queued") parts.push([`#${r.queue_pos} in queue`]);
  parts.push(["ratio " + fmtRatio(r.ratio)]);
  c.meta.replaceChildren(...parts.map(([t, cls]) => el("span", cls, t)));

  c.err.textContent = r.error || "";
  c.err.hidden = !r.error;
}

function render() {
  updateFilters();
  const list = $("list");
  const needle = $("search").value.trim().toLowerCase();
  const test = FILTERS.find((f) => f[0] === filter)[2];
  const shown = rows
    .filter((r) => test(r) && (!needle || r.name.toLowerCase().includes(needle)))
    .sort((a, b) => a.queue_pos - b.queue_pos);

  const keep = new Set(shown.map(keyOf));
  for (const [k, c] of cards) {
    if (!keep.has(k)) { c.root.remove(); cards.delete(k); }
  }

  let empty = $("empty");
  if (!shown.length) {
    if (!empty) { empty = el("div", "empty"); empty.id = "empty"; list.append(empty); }
    empty.replaceChildren();
    if (rows.length) {
      empty.append(el("strong", null, "Nothing matches"), el("span", null, "Try another filter or search."));
    } else {
      const img = el("img");
      img.src = "/icon.svg"; img.width = 56; img.height = 56; img.alt = "";
      empty.append(img, el("strong", null, "No torrents yet"),
        el("span", null, "Paste a magnet link above, upload a .torrent file, or drop one on this page."));
    }
    return;
  }
  if (empty) empty.remove();

  let prev = null;
  for (const r of shown) {
    let c = cards.get(keyOf(r));
    if (!c) { c = makeCard(); cards.set(keyOf(r), c); }
    updateCard(c, r);
    const want = prev ? prev.nextSibling : list.firstChild;
    if (want !== c.root) list.insertBefore(c.root, want);
    prev = c.root;
    if (!c.details.hidden) loadDetails(c);
  }
}

// ---------- details ----------

function toggleDetails(c) {
  if (c.row.id == null) return;
  c.details.hidden = !c.details.hidden;
  c.root.classList.toggle("open", !c.details.hidden);
  c.more.title = c.details.hidden ? "Show details" : "Hide details";
  c.more.setAttribute("aria-label", c.more.title);
  c.more.setAttribute("aria-expanded", String(!c.details.hidden));
  if (!c.details.hidden) { c.built = false; loadDetails(c); }
}

async function loadDetails(c) {
  if (c.loading || c.row.id == null) return;
  c.loading = true;
  try {
    c.data = await api(`/api/torrents/${c.row.id}`);
    renderDetails(c);
  } catch (e) {
    c.details.replaceChildren(el("div", "errtext", e.message));
  } finally {
    c.loading = false;
  }
}

function renderDetails(c) {
  const d = c.data;
  if (!c.built) {
    c.details.replaceChildren();
    const tabs = el("div", "tabs");
    tabs.setAttribute("role", "tablist");
    for (const [id, label] of [["files", "Files"], ["info", "Info"], ["peers", "Peers"], ["options", "Options"]]) {
      const b = btn(label, () => { c.tab = id; c.built = false; renderDetails(c); });
      b.setAttribute("role", "tab");
      b.setAttribute("aria-selected", String(c.tab === id));
      tabs.append(b);
    }
    c.body = el("div");
    c.details.append(tabs, c.body);
    c.built = true;
    c.fileRows = null;
  }
  ({ files: renderFiles, info: renderInfo, peers: renderPeers, options: renderOptions })[c.tab](c, d);
}

function renderFiles(c, d) {
  if (!d.files.length) {
    c.body.replaceChildren(el("p", "muted", "The file list appears once the metadata is known."));
    return;
  }
  if (!c.fileRows || c.fileRows.length !== d.files.length) {
    const box = el("div", "files");
    c.fileRows = d.files.map((f) => {
      const line = el("label", "file");
      const cb = el("input");
      cb.type = "checkbox";
      cb.addEventListener("change", () => setWanted(c));
      const path = el("span", "path");
      const size = el("span", "size");
      const bar = el("div", "progress");
      const fill = el("div");
      bar.append(fill);
      line.append(cb, path, size, bar);
      box.append(line);
      return { cb, path, size, fill, bar, index: f.index };
    });
    const tools = el("div", "row");
    tools.append(
      btn("Select all", () => { c.fileRows.forEach((f) => (f.cb.checked = true)); setWanted(c); }),
      btn("Select none", () => { c.fileRows.forEach((f) => (f.cb.checked = false)); setWanted(c); }),
      el("span", "muted", `${d.files.length} file${d.files.length === 1 ? "" : "s"}, ${fmtSize(d.row.total_bytes)}`),
    );
    c.body.replaceChildren(tools, box);
  }
  d.files.forEach((f, i) => {
    const fr = c.fileRows[i];
    if (document.activeElement !== fr.cb && !c.savingFiles) fr.cb.checked = f.wanted;
    fr.path.textContent = f.path;
    const p = f.size ? f.have / f.size : 1;
    fr.size.textContent = `${fmtPct(p)} of ${fmtSize(f.size)}`;
    fr.fill.style.width = (p * 100).toFixed(1) + "%";
    fr.bar.className = "progress " + (p >= 1 ? "seeding" : f.wanted ? "downloading" : "stopped");
  });
}

async function setWanted(c) {
  const wanted = c.fileRows.filter((f) => f.cb.checked).map((f) => f.index);
  if (!wanted.length) {
    toast("Select at least one file. To pause everything, stop the torrent.");
    c.fileRows.forEach((f, i) => (f.cb.checked = c.data.files[i].wanted));
    return;
  }
  c.savingFiles = true;
  try {
    await api(`/api/torrents/${c.row.id}/files`, { wanted });
    await loadDetails(c);
  } catch (e) {
    toast(e.message);
  } finally {
    c.savingFiles = false;
  }
}

function renderInfo(c, d) {
  // Built once per opening, so the button is not replaced under the pointer.
  if (c.body.dataset.tab !== "info") {
    c.body.dataset.tab = "info";
    c.infoList = el("dl", "kv");
    const tools = el("div", "row");
    tools.append(btn("Copy magnet link", () => copyText(c.data.magnet)));
    c.body.replaceChildren(c.infoList, tools);
  }
  const dl = c.infoList;
  dl.replaceChildren();
  const add = (k, v) => { if (v === "" || v == null) return; dl.append(el("dt", null, k), v instanceof Node ? v : el("dd", null, v)); };
  const dd = (node) => { const e = el("dd"); e.append(node); return e; };
  add("Location", d.row.download_dir);
  add("Size", `${fmtSize(d.row.total_bytes)} (${fmtSize(d.row.have_bytes)} downloaded)`);
  add("Uploaded", `${fmtSize(d.row.uploaded_bytes)} · ratio ${fmtRatio(d.row.ratio)}`);
  add("Pieces", d.piece_count ? `${d.piece_count} × ${fmtSize(d.piece_size)}` : "");
  add("Info hash", dd(el("code", null, d.row.info_hash)));
  add("Added", fmtDate(d.row.added));
  add("Completed", fmtDate(d.row.done_date));
  add("Created", [fmtDate(d.creation_date), d.created_by].filter(Boolean).join(" · "));
  add("Comment", d.comment);
  add("Trackers", d.trackers.length ? dd(listOf(d.trackers)) : "None (DHT and peer exchange only)");
}

function listOf(items) {
  const box = el("div");
  for (const t of items) box.append(el("div", null, t));
  return box;
}

function renderPeers(c, d) {
  if (!d.peers.length) {
    c.body.replaceChildren(el("p", "muted", "Not connected to any peers."));
    return;
  }
  const table = el("table", "peers");
  const head = el("tr");
  for (const h of ["Address", "Client", "Connection", "Downloaded", "Uploaded"]) head.append(el("th", null, h));
  table.append(head);
  for (const p of d.peers) {
    const tr = el("tr");
    for (const v of [p.addr, p.client || "", p.transport, fmtSize(p.downloaded), fmtSize(p.uploaded)]) tr.append(el("td", null, v));
    table.append(tr);
  }
  c.body.replaceChildren(table);
}

function renderOptions(c, d) {
  if (c.body.dataset.tab === "options") return; // Built once per opening.
  c.body.dataset.tab = "options";
  const id = d.row.id;
  const queue = el("div", "row");
  queue.append(el("span", "muted", "Queue:"),
    btn("Top", () => act([id], "queue-top")), btn("Up", () => act([id], "queue-up")),
    btn("Down", () => act([id], "queue-down")), btn("Bottom", () => act([id], "queue-bottom")));
  const run = el("div", "row");
  run.append(
    btn("Start now", () => act([id], "start-now"), { title: "Start now, ignoring the download queue" }),
    btn("Verify local data", () => act([id], "verify")),
  );

  const ratio = el("div", "row");
  const mode = d.ratio_mode || { mode: "global" };
  const sel = el("select");
  for (const [v, label] of [["global", "Use global seed ratio"], ["unlimited", "Seed forever"], ["custom", "Stop at ratio"]]) {
    const o = el("option", null, label); o.value = v; sel.append(o);
  }
  sel.value = mode.mode;
  const num = el("input");
  num.type = "number"; num.min = "0"; num.step = "0.1"; num.style.width = "80px";
  num.value = mode.mode === "custom" ? mode.value : "2.0";
  num.hidden = sel.value !== "custom";
  const save = async () => {
    num.hidden = sel.value !== "custom";
    const body = sel.value === "custom" ? { mode: "custom", value: Number(num.value) || 0 } : { mode: sel.value };
    try { await api(`/api/torrents/${id}/ratio`, body); toast("Saved"); } catch (e) { toast(e.message); }
  };
  sel.addEventListener("change", save);
  num.addEventListener("change", save);
  ratio.append(el("span", "muted", "Seeding:"), sel, num);
  c.body.replaceChildren(run, queue, ratio);
}

// ---------- remove dialog ----------

function askRemove(r) {
  removing = r;
  $("removeText").textContent = `Remove “${r.name}” from the list?`;
  $("removeData").checked = false;
  $("removeWarn").hidden = true;
  $("removeOk").textContent = "Remove";
  $("removeDlg").showModal();
}
// ---------- adding ----------

async function uploadFiles(files) {
  let added = 0;
  for (const f of files) {
    try { await api("/api/torrents/upload", await f.arrayBuffer(), true); added++; }
    catch (e) { toast(f.name + ": " + e.message); }
  }
  if (added) toast(`Added ${added} torrent${added === 1 ? "" : "s"}`);
  refresh();
}

async function addUris(text) {
  const uris = text.split(/\s+/).filter(Boolean);
  if (!uris.length) return false;
  try {
    await api("/api/torrents/add", { uris });
    toast(uris.some((u) => u.startsWith("magnet:")) ? "Added; fetching metadata from peers…" : "Added");
    refresh();
    return true;
  } catch (e) {
    toast(e.message);
    return false;
  }
}

// ---------- polling ----------

async function refresh() {
  try {
    const [s, t] = await Promise.all([api("/api/session"), api("/api/torrents")]);
    rows = t;
    const sp = $("speeds");
    const down = el("span", null, "↓ "), up = el("span", null, "↑ ");
    down.append(el("b", null, fmtSpeed(s.down_bps)));
    up.append(el("b", null, fmtSpeed(s.up_bps)));
    sp.replaceChildren(down, up);
    sp.title = "Total download and upload speed";
    document.title = s.down_bps || s.up_bps
      ? `↓ ${fmtSpeed(s.down_bps)} ↑ ${fmtSpeed(s.up_bps)} · Ferrent`
      : "Ferrent";
    $("alt").setAttribute("aria-pressed", String(s.alt_speed_enabled));
    $("banner").hidden = true;
    render();
  } catch (e) {
    const b = $("banner");
    b.textContent = `Lost connection to Ferrent (${e.message}). Retrying…`;
    b.hidden = false;
  }
}

function setup() {
  buildFilters();

  $("addForm").addEventListener("submit", async (ev) => {
    ev.preventDefault();
    if (await addUris($("uri").value)) $("uri").value = "";
  });
  $("uploadBtn").addEventListener("click", () => $("file").click());
  $("file").addEventListener("change", async () => {
    await uploadFiles([...$("file").files]);
    $("file").value = "";
  });
  $("search").addEventListener("input", render);
  $("startAll").addEventListener("click", () => act("all", "start"));
  $("stopAll").addEventListener("click", () => act("all", "stop"));
  $("theme").addEventListener("click", () => {
    theme = THEMES[(THEMES.indexOf(theme) + 1) % THEMES.length];
    try {
      localStorage.setItem("ferrent-theme", theme);
    } catch {
      // Storage blocked: the choice lasts until the page is reloaded.
    }
    applyTheme();
  });
  $("alt").addEventListener("click", () => {
    const on = $("alt").getAttribute("aria-pressed") !== "true";
    api("/api/alt-speed", { enabled: on }).then(refresh).catch((e) => toast(e.message));
  });

  $("removeData").addEventListener("change", () => {
    const del = $("removeData").checked;
    $("removeWarn").hidden = !del;
    $("removeOk").textContent = del ? "Remove and delete files" : "Remove";
  });
  $("removeDlg").addEventListener("close", () => {
    if ($("removeDlg").returnValue === "ok" && removing) {
      act([removing.id], $("removeData").checked ? "remove-data" : "remove");
    }
    removing = null;
  });

  // Paste a magnet link anywhere outside a text field.
  document.addEventListener("paste", (ev) => {
    if (ev.target instanceof HTMLInputElement) return;
    const text = ev.clipboardData?.getData("text") || "";
    if (/^\s*magnet:/i.test(text)) { ev.preventDefault(); addUris(text); }
  });
  // "/" focuses the search box.
  document.addEventListener("keydown", (ev) => {
    if (ev.key === "/" && !(ev.target instanceof HTMLInputElement) && !$("removeDlg").open) {
      ev.preventDefault();
      $("search").focus();
    }
  });

  // Drag and drop .torrent files onto the page.
  let depth = 0;
  const hasFiles = (ev) => [...(ev.dataTransfer?.types || [])].includes("Files");
  document.addEventListener("dragenter", (ev) => { if (hasFiles(ev)) { depth++; $("drop").hidden = false; } });
  document.addEventListener("dragleave", () => { if (--depth <= 0) { depth = 0; $("drop").hidden = true; } });
  document.addEventListener("dragover", (ev) => { if (hasFiles(ev)) ev.preventDefault(); });
  document.addEventListener("drop", (ev) => {
    if (!hasFiles(ev)) return;
    ev.preventDefault();
    depth = 0;
    $("drop").hidden = true;
    uploadFiles([...ev.dataTransfer.files].filter((f) => /\.torrent$/i.test(f.name)));
  });

  refresh();
  setInterval(() => { if (!document.hidden) refresh(); }, POLL_MS);
  document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });
}

setup();
