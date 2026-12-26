<p align="center">
  <img src="./assets/hero-banner.svg" alt="Sidepipe — Local-First Context Engine & Zero-Trust MCP Memory Bus" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-2021-09090b?style=flat-square&labelColor=09090b&color=27272a" alt="Rust 2021" />
  <img src="https://img.shields.io/badge/SQLite-WAL%20%2B%20FTS5-09090b?style=flat-square&labelColor=09090b&color=27272a" alt="SQLite WAL FTS5" />
  <img src="https://img.shields.io/badge/License-Apache--2.0-09090b?style=flat-square&labelColor=09090b&color=22c55e" alt="Apache-2.0" />
  <a href="https://intitech.dev/"><img src="https://img.shields.io/badge/Built%20by-INTITECH-09090b?style=flat-square&labelColor=09090b&color=27272a" alt="INTITECH" /></a>
</p>

# Sidepipe

Local-first, cross-device context engine and zero-trust MCP memory bus built on the **Local-Exhaust Computing** paradigm.

> **Status:** Spec, Contracts, Architecture Docs & v0.1.0 Rust workspace (`crates/sidepipe-core` + `crates/sidepiped`) using `rusqlite 0.32` (bundled WAL + FTS5), `serde`, `regex`, `sha2`, `uuid`, `anyhow`, and `clap`.

<p align="center">
  <img src="./assets/architecture.svg" alt="Sidepipe Architecture" width="100%" />
</p>

## Documentation & Contracts

- [PRD.md](./PRD.md) — Product Requirements Document (vision, dual-track open-core strategy, security model, roadmap)
- [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md) — System architecture, crate boundaries, ingestion flow, Phase 2–4 evolution
- [docs/SECURITY_AND_THREAT_MODEL.md](./docs/SECURITY_AND_THREAT_MODEL.md) — Threat matrix, pre-ingestion scrubbing, ACL tokens, credential exclusions
- [docs/DATA_MODEL_AND_SYNC.md](./docs/DATA_MODEL_AND_SYNC.md) — Schema invariants, FTS5 search, TTL decay, E2EE sync protocol
- [docs/ADAPTER_SDK.md](./docs/ADAPTER_SDK.md) — `AdapterV1` plugin authoring guide & checklist
- [docs/RUNBOOK.md](./docs/RUNBOOK.md) — Build, test, CLI, MCP wiring, and troubleshooting
- [docs/NEXT_STEPS.md](./docs/NEXT_STEPS.md) — Full prioritized roadmap (dogfooding, hardening, Tauri UI, Android, Wasm open-core)
- [extensions/sidepipe-bridge/README.md](./extensions/sidepipe-bridge/README.md) — MV3 Defender-friendly browser extension (Native Messaging bridge)
- [apps/sidepipe-android/README.md](./apps/sidepipe-android/README.md) — Kotlin Android Companion (`NotificationListenerService` + `WorkManager` → `sidepiped serve`)
- [apps/sidepipe-ui/README.md](./apps/sidepipe-ui/README.md) — Tauri 2.0 Global Command Palette (`Ctrl+Space`) UI scaffold
- [scripts/install-watch-task.ps1](./scripts/install-watch-task.ps1) — Registers `SidepipeWatch` Windows Scheduled Task at logon
- [contracts/schema.sql](./contracts/schema.sql) — SQLite (WAL + FTS5) canonical database schema
- [contracts/adapter-v1.schema.json](./contracts/adapter-v1.schema.json) — JSON Schema (Draft 2020-12) for `AdapterV1` plugins and normalized events
- [contracts/mcp-tools.schema.json](./contracts/mcp-tools.schema.json) — Scoped MCP tool contracts and default ACL profiles
- [contracts/scrub-and-noise.spec.md](./contracts/scrub-and-noise.spec.md) — Pre-Ingestion Scrubber, Noise Gate, Memory Decay (TTL), Session Stitching, and OS-safe SQLite snapshot rules

## Core Principles

1. **Local-first & zero-OAuth:** Read local disk exhaust (desktop) and live OS streams (Android) instead of begging cloud APIs.
2. **Pre-ingestion scrubbing:** Secrets, OTPs, JWTs, API keys, and payment cards are redacted in memory before writing to SQLite.
3. **Zero-trust agent bus:** Every MCP client gets a scoped capability token; coding agents do not see private chats by default.
4. **Never touch credential vaults:** Browser `Cookies`, `Login Data`, and `Web Data` are strictly forbidden.


---

Built by [INTITECH](https://intitech.dev/) · [github.com/intisor](https://github.com/intisor)
