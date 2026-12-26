# contextsync

Zero-knowledge, E2EE blind mailbox relay for **Sidepipe** cross-device sync over 4G/5G and any Wi-Fi network (hosted at `https://contextsync.intitech.dev`).

- **Stores only ciphertext** (`alg`, `nonce_b64`, `ciphertext_b64`) with automatic 7-day KV TTL.
- **No plaintext ever touches the server** — encryption keys never leave the user's phone & laptop.
- **Endpoints:**
  - `GET /health`
  - `POST /v1/push` (`X-Mailbox-Id` + `Authorization: Bearer <token>`)
  - `GET /v1/pull`
  - `POST /v1/ack` (`{ "ids": [...] }`)
