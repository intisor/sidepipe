const HOST_NAME = "com.sidepipe.bridge";
const MIN_DWELL_SEC = 3;
const FLUSH_ALARM = "sidepipe_flush";

const IGNORED_PREFIXES = [
  "chrome://",
  "edge://",
  "brave://",
  "about:",
  "devtools://",
  "file://",
  "chrome-extension://",
  "extension://"
];

const OAUTH_MARKERS = [
  "/oauth/",
  "/authorize?",
  "/callback?",
  "/login/oauth",
  "accounts.google.com/o/oauth"
];

let activeTab = null; // { tabId, url, title, startedAt }

chrome.runtime.onInstalled.addListener(async () => {
  const existing = await chrome.storage.local.get(["enabled", "queue", "blockedDomains"]);
  await chrome.storage.local.set({
    enabled: existing.enabled ?? true,
    queue: existing.queue ?? [],
    blockedDomains: existing.blockedDomains ?? []
  });
  chrome.alarms.create(FLUSH_ALARM, { periodInMinutes: 1 });
});

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === FLUSH_ALARM) flushQueue();
});

chrome.tabs.onActivated.addListener(async ({ tabId }) => {
  await finalizeActiveTab();
  try {
    const tab = await chrome.tabs.get(tabId);
    beginTab(tab);
  } catch {
    activeTab = null;
  }
});

chrome.tabs.onUpdated.addListener(async (tabId, changeInfo, tab) => {
  if (changeInfo.status === "complete" && tab.active) {
    if (activeTab && activeTab.tabId === tabId && activeTab.url !== tab.url) {
      await finalizeActiveTab();
    }
    beginTab(tab);
  }
});

chrome.windows.onFocusChanged.addListener(async (windowId) => {
  if (windowId === chrome.windows.WINDOW_ID_NONE) {
    await finalizeActiveTab();
  }
});

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg?.type === "flush") {
    flushQueue().then((res) => sendResponse(res));
    return true;
  }
  if (msg?.type === "status") {
    chrome.storage.local.get(["enabled", "queue", "blockedDomains"]).then((st) => {
      sendResponse({
        enabled: st.enabled ?? true,
        queued: (st.queue ?? []).length,
        blockedDomains: st.blockedDomains ?? []
      });
    });
    return true;
  }
  return false;
});

function beginTab(tab) {
  if (!tab?.url || shouldIgnoreUrl(tab.url)) {
    activeTab = null;
    return;
  }
  activeTab = {
    tabId: tab.id,
    url: tab.url,
    title: tab.title || "",
    startedAt: Date.now()
  };
}

function shouldIgnoreUrl(url) {
  const lower = url.toLowerCase();
  if (IGNORED_PREFIXES.some((p) => lower.startsWith(p))) return true;
  if (OAUTH_MARKERS.some((m) => lower.includes(m))) return true;
  return false;
}

function extractDomain(url) {
  try {
    return new URL(url).hostname.toLowerCase();
  } catch {
    return "";
  }
}

async function makeDedupKey(url, bucketMs) {
  const raw = `ext|${bucketMs}|${url}`;
  const data = new TextEncoder().encode(raw);
  const hashBuf = await crypto.subtle.digest("SHA-256", data);
  return Array.from(new Uint8Array(hashBuf))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

async function finalizeActiveTab() {
  if (!activeTab) return;
  const current = activeTab;
  activeTab = null;

  const { enabled = true, blockedDomains = [], queue = [] } =
    await chrome.storage.local.get(["enabled", "blockedDomains", "queue"]);
  if (!enabled) return;

  const dwellSec = Math.floor((Date.now() - current.startedAt) / 1000);
  if (dwellSec < MIN_DWELL_SEC) return;

  const domain = extractDomain(current.url);
  if (!domain) return;
  if (blockedDomains.some((d) => domain === d || domain.endsWith(`.${d}`))) return;

  const bucket = (domain === "localhost" || domain === "127.0.0.1")
    ? Math.floor(current.startedAt / (5 * 60 * 1000))
    : current.startedAt;

  const event = {
    dedup_key: await makeDedupKey(current.url, bucket),
    event_type: "visit",
    occurred_at: current.startedAt,
    title: (current.title || domain).slice(0, 512),
    search_text: `${current.title} ${domain} ${current.url}`.slice(0, 16384),
    payload: {
      url: current.url,
      domain,
      referrer_url: null,
      dwell_time_sec: dwellSec,
      browser: "extension"
    }
  };

  queue.push(event);
  // Keep queue bounded so offline storage never balloons
  const bounded = queue.slice(-500);
  await chrome.storage.local.set({ queue: bounded });
  await flushQueue();
}

async function flushQueue() {
  const { queue = [] } = await chrome.storage.local.get(["queue"]);
  if (queue.length === 0) return { ok: true, sent: 0 };

  return new Promise((resolve) => {
    chrome.runtime.sendNativeMessage(HOST_NAME, { events: queue }, async (response) => {
      if (chrome.runtime.lastError || !response?.ok) {
        resolve({
          ok: false,
          error: chrome.runtime.lastError?.message || "native host rejected batch"
        });
        return;
      }
      await chrome.storage.local.set({ queue: [] });
      resolve({ ok: true, sent: response.inserted ?? queue.length });
    });
  });
}
