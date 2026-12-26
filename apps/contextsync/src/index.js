/**
 * contextsync — Zero-knowledge E2EE blind mailbox relay (Cloudflare Worker + KV).
 *
 * Security invariants:
 * - Stores ONLY opaque encrypted blobs (`nonce_b64`, `ciphertext_b64`) with a 7-day TTL.
 * - Never sees or logs plaintext events, titles, URLs, or E2EE keys.
 * - Auth token is stored only as SHA-256 hash (`mailbox_id` -> `auth_hash`).
 */

const TTL_SECONDS = 7 * 24 * 60 * 60; // 7 days auto-expiry
const MAX_BODY_BYTES = 512 * 1024; // 512 KB per encrypted batch
const MAX_PULL_BATCH = 50;

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const path = url.pathname;
    const method = request.method;

    if (method === "GET" && path === "/health") {
      return json(200, {
        ok: true,
        service: "contextsync",
        mode: "e2ee-blind-relay",
        ttl_seconds: TTL_SECONDS,
      });
    }

    if (method === "POST" && path === "/v1/push") {
      const auth = await authenticate(request, env, true);
      if (!auth.ok) return json(auth.status, { ok: false, error: auth.error });

      const raw = await request.text();
      if (raw.length > MAX_BODY_BYTES) {
        return json(413, { ok: false, error: "payload too large" });
      }
      let body;
      try {
        body = JSON.parse(raw);
      } catch {
        return json(400, { ok: false, error: "invalid json" });
      }

      if (
        typeof body.nonce_b64 !== "string" ||
        typeof body.ciphertext_b64 !== "string" ||
        body.nonce_b64.length < 12 ||
        body.ciphertext_b64.length < 16
      ) {
        return json(400, { ok: false, error: "missing nonce_b64 or ciphertext_b64" });
      }

      const id = `${Date.now()}-${crypto.randomUUID()}`;
      const key = `blob:${auth.mailboxId}:${id}`;
      await env.CONTEXTSYNC_KV.put(
        key,
        JSON.stringify({
          id,
          created_at: Date.now(),
          alg: body.alg || "AES-256-GCM",
          nonce_b64: body.nonce_b64,
          ciphertext_b64: body.ciphertext_b64,
        }),
        { expirationTtl: TTL_SECONDS }
      );
      return json(200, { ok: true, id, mailbox_id: auth.mailboxId });
    }

    if (method === "GET" && path === "/v1/pull") {
      const auth = await authenticate(request, env, false);
      if (!auth.ok) return json(auth.status, { ok: false, error: auth.error });

      const prefix = `blob:${auth.mailboxId}:`;
      const listed = await env.CONTEXTSYNC_KV.list({ prefix, limit: MAX_PULL_BATCH });
      const blobs = [];
      for (const entry of listed.keys) {
        const val = await env.CONTEXTSYNC_KV.get(entry.name);
        if (val) {
          try {
            blobs.push(JSON.parse(val));
          } catch {
            // Skip malformed entry safely
          }
        }
      }
      return json(200, {
        ok: true,
        mailbox_id: auth.mailboxId,
        count: blobs.length,
        blobs,
      });
    }

    if (method === "POST" && path === "/v1/ack") {
      const auth = await authenticate(request, env, false);
      if (!auth.ok) return json(auth.status, { ok: false, error: auth.error });

      let body;
      try {
        body = await request.json();
      } catch {
        return json(400, { ok: false, error: "invalid json" });
      }
      const ids = Array.isArray(body.ids) ? body.ids : [];
      let deleted = 0;
      for (const id of ids) {
        if (typeof id === "string" && id.length > 0 && id.length < 128 && !id.includes(":")) {
          await env.CONTEXTSYNC_KV.delete(`blob:${auth.mailboxId}:${id}`);
          deleted += 1;
        }
      }
      return json(200, { ok: true, deleted });
    }

    return json(404, { ok: false, error: "not found" });
  },
};

async function authenticate(request, env, allowRegister) {
  const mailboxId = (request.headers.get("X-Mailbox-Id") || "").trim().toLowerCase();
  if (!/^[a-f0-9]{16,64}$/.test(mailboxId)) {
    return { ok: false, status: 400, error: "invalid X-Mailbox-Id (expected 16-64 hex chars)" };
  }
  const authHeader = request.headers.get("Authorization") || "";
  const match = authHeader.match(/^Bearer\s+(.+)$/i);
  if (!match) {
    return { ok: false, status: 401, error: "missing Bearer token" };
  }
  const tokenHash = await sha256Hex(match[1].trim());
  const metaKey = `meta:${mailboxId}`;
  const storedHash = await env.CONTEXTSYNC_KV.get(metaKey);

  if (!storedHash) {
    if (!allowRegister) {
      return { ok: false, status: 404, error: "mailbox not found" };
    }
    await env.CONTEXTSYNC_KV.put(metaKey, tokenHash);
    return { ok: true, mailboxId };
  }

  if (!timingSafeEqual(storedHash, tokenHash)) {
    return { ok: false, status: 403, error: "invalid mailbox token" };
  }
  return { ok: true, mailboxId };
}

async function sha256Hex(input) {
  const data = new TextEncoder().encode(input);
  const digest = await crypto.subtle.digest("SHA-256", data);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

function timingSafeEqual(a, b) {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) {
    diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  }
  return diff === 0;
}

function json(status, body) {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "Content-Type": "application/json",
      "Cache-Control": "no-store",
    },
  });
}
