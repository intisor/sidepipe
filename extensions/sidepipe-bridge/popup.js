const enabledEl = document.getElementById("enabled");
const queuedEl = document.getElementById("queued");
const blockedEl = document.getElementById("blocked");
const statusEl = document.getElementById("status");

async function loadStatus() {
  const st = await chrome.runtime.sendMessage({ type: "status" });
  enabledEl.checked = st.enabled;
  queuedEl.textContent = String(st.queued);
  blockedEl.value = (st.blockedDomains || []).join("\n");
}

enabledEl.addEventListener("change", async () => {
  await chrome.storage.local.set({ enabled: enabledEl.checked });
  statusEl.textContent = enabledEl.checked ? "Capture enabled." : "Capture paused.";
});

document.getElementById("save").addEventListener("click", async () => {
  const domains = blockedEl.value
    .split(/\r?\n/)
    .map((d) => d.trim().toLowerCase())
    .filter(Boolean);
  await chrome.storage.local.set({ blockedDomains: domains });
  statusEl.textContent = `Saved ${domains.length} blocked domain(s).`;
});

document.getElementById("flush").addEventListener("click", async () => {
  statusEl.textContent = "Flushing...";
  const res = await chrome.runtime.sendMessage({ type: "flush" });
  if (res?.ok) {
    statusEl.textContent = `Sent ${res.sent} event(s) to sidepiped.`;
  } else {
    statusEl.textContent = `Host unreachable: ${res?.error || "unknown"}`;
  }
  await loadStatus();
});

loadStatus();
