// Tauri 2.0 Command Palette UI (talks strictly to sidepipe-core via invoke())
const resultsEl = document.getElementById("results");
const queryEl = document.getElementById("query");
const briefEl = document.getElementById("view-brief");
const journalEl = document.getElementById("view-journal");
const sessionsEl = document.getElementById("view-sessions");
const statusEl = document.getElementById("view-status");
const bannerEl = document.getElementById("banner");
let activeType = "";

async function invokeTauri(cmd, args = {}) {
  const fn = window.__TAURI__?.core?.invoke;
  if (!fn) return null;
  return fn(cmd, args);
}

function showBanner(msg) {
  bannerEl.style.display = "block";
  bannerEl.innerHTML = `<div class="snippet" style="color:var(--ink);margin:0;">${escapeHtml(msg)}</div>`;
}

function fmtTime(ms) {
  if (!ms) return "-";
  return new Date(ms).toLocaleString();
}

function escapeHtml(s) {
  return String(s || "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

async function runSearch() {
  const q = queryEl.value.trim();
  if (!q) {
    resultsEl.innerHTML = `<div class="card"><div class="snippet">type a keyword to search local sidepipe.db (whatsapp, tabs, antigravity, powershell, commits).</div></div>`;
    return;
  }
  const hits = await invokeTauri("search_context", {
    query: q,
    eventType: activeType || null,
    limit: 25,
  });
  if (!hits) {
    resultsEl.innerHTML = `<div class="card"><div class="snippet">preview mode: launch via sidepipe-ui.exe (ctrl+alt+s).</div></div>`;
    return;
  }
  resultsEl.innerHTML =
    hits
      .map(
        (h) => `<div class="card">
          <div class="title">${escapeHtml(h.title)}</div>
          <div class="snippet">${escapeHtml(h.snippet)}</div>
          <div class="meta"><span>${escapeHtml(h.event_type)}</span><span>${escapeHtml(h.source_id)}</span><span>${fmtTime(h.occurred_at)}</span></div>
        </div>`
      )
      .join("") || `<div class="card"><div class="snippet">no matches for "${escapeHtml(q)}".</div></div>`;
}

async function loadBrief() {
  const b = await invokeTauri("get_daily_brief", { hours: 24 });
  if (!b) {
    briefEl.innerHTML = `<div class="card"><div class="snippet">unavailable outside tauri shell.</div></div>`;
    return;
  }
  const renderSection = (title, items) => {
    const body = (items || [])
      .map(
        (it) => `<div class="card">
          <div class="title">${escapeHtml(it.title)}</div>
          ${it.preview ? `<div class="snippet">${escapeHtml(it.preview)}</div>` : ""}
          <div class="meta"><span>${escapeHtml(it.source_id || "")}</span><span>${fmtTime(it.occurred_at)}</span></div>
        </div>`
      )
      .join("") || `<div class="card"><div class="snippet">(none in window)</div></div>`;
    return `<div class="title" style="margin:12px 0 6px;">${title} (${(items || []).length})</div>${body}`;
  };
  briefEl.innerHTML =
    `<div class="card"><div class="title">daily brief (last ${b.window_hours}h)</div><div class="stat-line">events: ${b.total_events} | redactions: ${b.total_redactions}</div></div>` +
    renderSection("shipped & active work", b.shipped) +
    renderSection("open commitments", b.open_commitments) +
    renderSection("reply debt", b.reply_debt) +
    renderSection("opportunity radar (jobs / grants / hackathons)", b.opportunities);
}

async function loadJournal() {
  const entries = await invokeTauri("build_journal", { hours: 24, limit: 20 });
  journalEl.innerHTML =
    (entries || [])
      .map((j) => {
        const evs = (j.events || [])
          .map((e) => {
            const desc = (e.description || "").slice(0, 600);
            return `<div class="snippet">&gt; <strong>[${escapeHtml(e.source_id)}]</strong> ${escapeHtml(e.title)}\n${escapeHtml(desc)}</div>`;
          })
          .join("");
        return `<div class="card">
          <div class="title">${escapeHtml(j.title)} (${j.event_count} events)</div>
          <div class="meta"><span>${escapeHtml(j.summary)}</span><span>${j.duration_sec || 0}s</span></div>
          ${evs}
        </div>`;
      })
      .join("") || `<div class="card"><div class="snippet">no journal entries in last 24h.</div></div>`;
}

async function loadSessions() {
  const list = await invokeTauri("get_recent_sessions", { hours: 24, limit: 30 });
  sessionsEl.innerHTML =
    (list || [])
      .map(
        (s) => `<div class="card">
          <div class="title">${escapeHtml(s.title)}</div>
          <div class="snippet">${escapeHtml(s.summary)} (${s.event_count} events)</div>
          <div class="meta"><span>${fmtTime(s.started_at)}</span><span>-&gt; ${fmtTime(s.ended_at)}</span></div>
        </div>`
      )
      .join("") || `<div class="card"><div class="snippet">no sessions in last 24h.</div></div>`;
}

async function loadStatus() {
  const st = await invokeTauri("get_status");
  if (!st) {
    statusEl.innerHTML = `<div class="card"><div class="snippet">unavailable outside tauri shell.</div></div>`;
    return;
  }
  const devs = (st.devices || [])
    .map(
      (d) =>
        `<div class="stat-line">&gt; <strong>${escapeHtml(d.device_id)}</strong> [${escapeHtml(d.platform)}] events=${d.events} last=${fmtTime(d.last_ingested_ms)}</div>`
    )
    .join("");
  const comms = (st.open_commitments || [])
    .map(
      (c) => `<div class="card">
        <div class="title">${escapeHtml(c.title)}</div>
        <div class="meta"><span>${escapeHtml(c.source_id)}</span><span>${fmtTime(c.occurred_at)}</span></div>
        <div class="row-actions"><button class="btn" data-done="${escapeHtml(c.event_id)}">mark done</button></div>
      </div>`
    )
    .join("");
  statusEl.innerHTML = `
    <div class="card">
      <div class="title">system status</div>
      <div class="stat-line">db: ${escapeHtml(st.db_path)}</div>
      <div class="stat-line">events: ${st.events} | sessions: ${st.sessions}</div>
    </div>
    <div class="card">
      <div class="title">connected devices</div>
      ${devs || '<div class="snippet">none yet</div>'}
    </div>
    <div class="title" style="margin:12px 0 6px;">open commitments (${(st.open_commitments || []).length})</div>
    ${comms || '<div class="card"><div class="snippet">no open commitments.</div></div>'}
  `;
  statusEl.querySelectorAll("button[data-done]").forEach((b) => {
    b.addEventListener("click", async () => {
      await invokeTauri("mark_commitment_done", { eventId: b.dataset.done });
      showBanner("marked commitment as done.");
      loadStatus();
    });
  });
}

document.getElementById("quick-pull").addEventListener("click", async () => {
  showBanner("pulling from contextsync.intitech.dev...");
  try {
    const msg = await invokeTauri("pull_relay_now");
    showBanner(msg || "pull complete.");
    loadStatus();
  } catch (e) {
    showBanner(`pull error: ${e}`);
  }
});

document.getElementById("btn-pair").addEventListener("click", async () => {
  try {
    const out = await invokeTauri("pair_relay");
    showBanner("fresh sidepipe://pair link generated and copied to clipboard.\n" + out);
  } catch (e) {
    showBanner(`pair error: ${e}`);
  }
});

queryEl.addEventListener("input", () => runSearch());

document.querySelectorAll(".chip[data-type]").forEach((chip) => {
  chip.addEventListener("click", () => {
    document.querySelectorAll(".chip[data-type]").forEach((c) => c.classList.remove("active"));
    chip.classList.add("active");
    activeType = chip.dataset.type || "";
    runSearch();
  });
});

document.querySelectorAll(".tab").forEach((tab) => {
  tab.addEventListener("click", async () => {
    document.querySelectorAll(".tab").forEach((t) => t.classList.remove("active"));
    tab.classList.add("active");
    const target = tab.dataset.tab;
    ["search", "brief", "journal", "sessions", "status", "privacy"].forEach((id) => {
      document.getElementById(`view-${id}`).style.display = target === id ? "block" : "none";
    });
    if (target === "brief") await loadBrief();
    if (target === "journal") await loadJournal();
    if (target === "sessions") await loadSessions();
    if (target === "status") await loadStatus();
  });
});

document.querySelectorAll("button[data-wipe]").forEach((btn) => {
  btn.addEventListener("click", async () => {
    const minutes = Number(btn.dataset.wipe);
    const n = await invokeTauri("panic_wipe", { minutes });
    showBanner(`panic wipe removed ${n} event(s) from the last ${minutes}m.`);
  });
});

runSearch();
