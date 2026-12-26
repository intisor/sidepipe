# Sanitization, Noise Gate, TTL & Snapshot Specification (v0.1)

This specification defines the mandatory, deterministic guardrails executed by `sidepiped` **before** any event is persisted to SQLite.

---

## 1. Pre-Ingestion Scrubber (Mandatory, In-Memory)

Every `title`, `search_text`, and string field inside `payload_json` passes through the scrubber before hitting disk. Each replacement increments `events.scrub_count`.

### Deterministic Secret & PII Patterns

| Category | Pattern / Heuristic | Replacement |
|---|---|---|
| OpenAI / Anthropic / API Keys | `sk-[A-Za-z0-9_-]{20,}`, `AIza[0-9A-Za-z\-_]{35}`, `gh[pousr]_[A-Za-z0-9]{36,}` | `[REDACTED_API_KEY]` |
| AWS Access Keys | `AKIA[0-9A-Z]{16}` | `[REDACTED_AWS_KEY]` |
| JWT Tokens | `eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}` | `[REDACTED_JWT]` |
| Bearer / Auth Headers | `(?i)(authorization|bearer)\s*[:=]\s*['"]?[A-Za-z0-9._\-]{16,}` | `[REDACTED_AUTH]` |
| `.env` Secret Assignments | `(?i)(password|passwd|secret|api_key|token|private_key)\s*[:=]\s*['"]?[^\s'"]{8,}` | `$1=[REDACTED_SECRET]` |
| OTP / Verification Codes | `(?i)(otp|code|pin|verification|passcode)[^0-9]{0,16}\b\d{4,8}\b` | `[REDACTED_OTP]` |
| Payment Cards (Luhn check) | 13–19 digit sequences (optionally dashed/spaced) passing Luhn validation | `[REDACTED_CARD]` |
| High-Entropy Strings | Whitespace-delimited tokens >= 32 chars with Shannon entropy >= 4.5 bits/char (excluding URLs/paths and SHA hashes inside `artifact.sha256` / `commit_hash`) | `[REDACTED_HIGH_ENTROPY]` |

---

## 2. Noise Gate (Drop Before Storage)

Events matching any rule below are dropped at ingestion and counted in `dropped_noise_count`:

### Browser (`chromium_history`)
- Domains in `domain_blacklist` (default user-editable list).
- Non-content schemes: `chrome://`, `edge://`, `brave://`, `about:`, `devtools://`, `file://` (unless explicitly enabled).
- OAuth / SSO bounce URLs matching `/oauth/`, `/authorize?`, `/callback?`, `/login/oauth`, `accounts.google.com/o/oauth`.
- `localhost` / `127.0.0.1` reload spam: deduplicate repeated visits to the same `localhost` URL within a 5-minute bucket (keep at most 1 per bucket).
- Visits with `dwell_time_sec` known and `< 3`.

### Shell & Git (`git_shell`)
- Bare navigation / read-only noise commands (`ls`, `dir`, `cd`, `pwd`, `cls`, `clear`, `exit`, `history`) are either dropped or forced to `retention_tier = 'ephemeral'`.
- Lines containing `export `, `set `, or `$env:` paired with secret names are scrubbed per Section 1 before storage.

### Android Notifications (`android_notifications`)
- System/sync boilerplate:
  - `"Checking for new messages"`
  - `"Backup in progress"` / `"Uploading..."`
  - `"USB debugging connected"` / `"Charging"`
  - Aggregate summary stubs (`"3 messages from 2 chats"`).
- Packages listed in `app_blocklist`.

---

## 3. Memory Decay (TTL Tiers)

`expires_at` is computed at ingestion (`occurred_at + TTL`):

| Tier | TTL | Assigned To (Default) |
|---|---|---|
| `ephemeral` | **7 days** | Routine shell commands, raw foreground app switches |
| `standard` | **90 days** | General web `visit` events, non-starred `message` notifications |
| `long_term` | **NULL (permanent)** | `git_commit` artifacts, downloads/PDFs, `commitment` events, starred items, stitched `sessions` |

A periodic maintenance pass executes:
```sql
DELETE FROM events WHERE expires_at IS NOT NULL AND expires_at < ? AND starred = 0;
```

---

## 4. Session Stitching Heuristic (Default v0.5)

- **Sliding Window:** `20 minutes` (1,200,000 ms) between consecutive events.
- **Affinity Signals** (any 1 merges event into the active session):
  - Same `workspace_path` / repo root.
  - Same `domain` (excluding generic search/social hubs).
  - Same canonical `entity_id`.
- **Singletons:** Events with no affinity and no neighbors remain standalone (`session_id = NULL`).

---

## 5. OS-Safe SQLite Snapshot Procedure

Adapters reading live desktop SQLite databases (e.g., Chromium `History`, VS Code `state.vscdb`) **must** follow this exact sequence:

1. **Forbidden Files Check:** Verify the target path does not match any `forbidden_paths` entry (`Cookies`, `Login Data`, `Web Data`, `Local State`).
2. **Ephemeral Copy:** Create a unique temp directory under `%TEMP%\sidepipe-snap-<uuid>`. Copy the target DB file, plus `-wal` and `-shm` sibling files if present.
3. **Open Read-Only:** Open the **snapshot copy** in read-only mode (`?mode=ro`). Never open the live file in read-write mode.
4. **Immutable Fallback:** If copy fails due to sharing lock, open only after retrying once with brief backoff (100 ms); do not bypass OS locks.
5. **Delta Read & Cleanup:** Query rows strictly greater than `cursor_json` (e.g., `last_visit_time`), emit the normalized batch, close the connection, and **always delete the temp snapshot directory** in a `finally` block.
