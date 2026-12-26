# Developer & Operator Runbook

## 1. Prerequisites

- Rust `stable-x86_64-pc-windows-msvc` (installed via `rustup`, verified at `1.100.1`)
- Visual Studio C++ Build Tools (for MSVC linker & bundled SQLite)
- Add `%USERPROFILE%\.cargo\bin` to `PATH` (restart terminal after installing `rustup`)

## 2. Build & Test

On Windows networks where Schannel revocation checks stall Cargo:

```powershell
$env:CARGO_HTTP_CHECK_REVOKE = "false"
cargo test --workspace
cargo build --release --workspace
```

Binary output: `target\release\sidepiped.exe`

## 3. Basic Usage (v0.1)

By default, the SQLite database lives at `%LOCALAPPDATA%\Sidepipe\sidepipe.db`. Override with `--db <path>`.

```powershell
# 1. Initialize database & register local device
.\target\release\sidepiped.exe init

# 2. Ingest Chrome/Edge/Brave History, PowerShell history, and a Git repo
.\target\release\sidepiped.exe ingest --workspace C:\path\to\your\repo

# 3. Create a scoped token for an IDE coding agent
.\target\release\sidepiped.exe token create vscode-agent --profile ide

# 4. Search context using the token
.\target\release\sidepiped.exe search "sqlite snapshot" --token sp_<your_token>

# 5. Panic wipe recent events (e.g., last 60 minutes)
.\target\release\sidepiped.exe wipe --minutes 60
```

## 4. Connecting `sidepiped` MCP Server

Example MCP client config (stdio transport):

```json
{
  "mcpServers": {
    "sidepipe": {
      "command": "C:\\path\\to\\SidePipe\\target\\release\\sidepiped.exe",
      "args": ["mcp", "--token", "sp_<your_ide_token>"]
    }
  }
}
```

Omit `--token` only when you explicitly want full unfiltered local access (e.g., personal assistant profile).

## 5. Troubleshooting

- **`Updating crates.io index` hangs or times out:** Set `$env:CARGO_HTTP_CHECK_REVOKE="false"` and `$env:CARGO_HTTP_TIMEOUT="120"`. If your ISP throttles IPv6 or `index.crates.io`, try switching networks or enabling a mirror in `%USERPROFILE%\.cargo\config.toml`.
- **`refusing to snapshot forbidden credential file`:** Expected safeguard if `--chromium` points at `Cookies`, `Login Data`, `Web Data`, or `Local State`. Point it at `History` instead.
- **`invalid or revoked ACL token`:** Tokens are stored hashed; recreate with `sidepiped token create <label> --profile ide`.
