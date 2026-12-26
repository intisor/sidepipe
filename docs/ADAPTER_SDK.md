# AdapterV1 SDK Guide

All Sidepipe harvesters implement the language-agnostic contract in [`contracts/adapter-v1.schema.json`](../contracts/adapter-v1.schema.json).

## 1. Contract Rules

Every adapter must:
1. Declare an `AdapterManifest` with `contract_version: "adapter-v1"`, explicit `declared_paths`, explicit `forbidden_paths`, and `requires_network: false`.
2. Emit `AdapterEmitBatch` objects containing:
   - `new_cursor`: opaque JSON persisted by `sidepiped` for incremental reads.
   - `dropped_noise_count`: count of junk items dropped inside the adapter.
   - `events`: array of `NormalizedEvent` matching one of the 5 primitives (`visit`, `message`, `artifact`, `action`, `commitment`).
3. Produce deterministic `dedup_key` values (>= 8 chars) so re-runs never duplicate rows.
4. Never open live SQLite files in read-write mode; always snapshot `+ -wal / -shm` to a temp directory and clean up on exit.

## 2. Minimal Emit Batch Example

```json
{
  "contract_version": "adapter-v1",
  "adapter_id": "git_shell",
  "source_id": "git_shell.powershell",
  "collected_at": 1798123456000,
  "new_cursor": { "last_line": 142 },
  "dropped_noise_count": 3,
  "events": [
    {
      "dedup_key": "a1b2c3d4e5f60718293a4b5c6d7e8f90",
      "event_type": "action",
      "occurred_at": 1798123450000,
      "title": "cargo test --workspace",
      "search_text": "cargo test --workspace",
      "payload": {
        "app_name": "powershell",
        "command_or_action": "cargo test --workspace",
        "workspace_path": null,
        "duration_sec": null,
        "exit_code": null
      }
    }
  ]
}
```

## 3. Authoring Checklist for New Adapters

- [ ] Validate emitted JSON against `contracts/adapter-v1.schema.json`.
- [ ] Verify credential files (`Cookies`, `Login Data`, `Web Data`, `Local State`) are never opened.
- [ ] Handle missing files or locked DBs gracefully without crashing the daemon.
- [ ] Test idempotency: running twice with the same source state yields `inserted=0` on the second run.
- [ ] Test secret scrubbing: confirm API keys/OTPs/JWTs in raw inputs are redacted by `sidepipe-core`.

## 4. Phase 4 Roadmap: Wasm Sandbox

Community adapters will compile to `wasm32-wasip1` so `sidepiped` can enforce capability sandboxing (read-only access strictly to `declared_paths`, zero network sockets, deterministic stdout JSONL output).
