mod adapters;
mod contextsync;
mod lan_ingest;
mod mcp;
mod snapshot;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use sidepipe_core::{AclScope, SidepipeDb};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

#[derive(Parser)]
#[command(
    name = "sidepiped",
    version,
    about = "Sidepipe local-first context daemon (v0.1)"
)]
struct Cli {
    /// Path to the Sidepipe SQLite database.
    #[arg(long, global = true)]
    db: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize the local SQLite database and register the local device.
    Init,
    /// Run desktop adapters once (Chromium History, PowerShell history, Git reflog).
    Ingest {
        /// Optional Git workspace root to read `.git/logs/HEAD`.
        #[arg(long)]
        workspace: Option<PathBuf>,
        /// Optional explicit path to a Chromium `History` SQLite file.
        #[arg(long)]
        chromium: Option<PathBuf>,
        /// Optional explicit path to PowerShell `ConsoleHost_history.txt`.
        #[arg(long)]
        ps_history: Option<PathBuf>,
        /// Skip auto-discovering Chromium browser profiles.
        #[arg(long)]
        no_chromium_auto: bool,
        /// Skip auto-discovering PowerShell history.
        #[arg(long)]
        no_ps_auto: bool,
        /// Defender-friendly mode: never read browser User Data folders directly;
        /// only ingest from the JSONL inbox drop folder + git/shell.
        #[arg(long)]
        inbox_only: bool,
    },
    /// Run as a low-overhead background daemon polling only when source files change.
    Watch {
        /// Poll interval in seconds (minimum 30s to stay friendly with OS & AV).
        #[arg(long, default_value_t = 300)]
        interval_sec: u64,
        /// Optional Git workspace root to watch `.git/logs/HEAD`.
        #[arg(long)]
        workspace: Option<PathBuf>,
        /// Defender-friendly mode: never touch browser User Data folders directly.
        #[arg(long)]
        inbox_only: bool,
    },
    /// Search stored events via FTS5.
    Search {
        query: String,
        #[arg(long, default_value_t = 15)]
        limit: usize,
        #[arg(long)]
        token: Option<String>,
    },
    /// Manage scoped capability tokens for MCP clients.
    Token {
        #[command(subcommand)]
        action: TokenCommands,
    },
    /// Run the stdio JSON-RPC 2.0 MCP server.
    Mcp {
        /// Capability token for scoped access. Omit only for full local access.
        #[arg(long)]
        token: Option<String>,
    },
    /// Panic wipe events captured in the last N minutes.
    Wipe {
        #[arg(long)]
        minutes: i64,
    },
    /// Run the Session Stitcher across unstitched events.
    Stitch,
    /// List stitched cross-app sessions from the last N hours.
    Sessions {
        #[arg(long, default_value_t = 24)]
        hours: i64,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        token: Option<String>,
    },
    /// Run TTL memory decay purge on expired non-starred events.
    Purge,
    /// Browser Native Messaging host (4-byte LE length-prefixed JSON on stdio).
    NativeHost,
    /// Manage extracted commitments (`list`, `done`, `dismiss`).
    Commitments {
        #[command(subcommand)]
        action: CommitmentCommands,
    },
    /// Run the authenticated HTTP ingest server for Android companion / LAN sync.
    Serve {
        /// Address to bind (`127.0.0.1:47891` local-only, or `0.0.0.0:47891` for Wi-Fi LAN).
        #[arg(long, default_value = "127.0.0.1:47891")]
        bind: String,
    },
    /// Manage canonical entities and alias timelines.
    Entities {
        #[command(subcommand)]
        action: EntityCommands,
    },
    /// Manage local event triggers (`IF match THEN action`).
    Triggers {
        #[command(subcommand)]
        action: TriggerCommands,
    },
    /// Output a deep structured daily journal (sessions + event descriptions/excerpts).
    Journal {
        #[arg(long, default_value_t = 24)]
        hours: i64,
        #[arg(long, default_value_t = 15)]
        limit: usize,
        #[arg(long)]
        token: Option<String>,
    },
    /// Generate a contextsync E2EE mailbox pairing config (for Android 4G/5G + Wi-Fi sync).
    Pair {
        #[arg(long, default_value = contextsync::DEFAULT_RELAY_URL)]
        relay: String,
    },
    /// Pull, decrypt (AES-256-GCM), ingest, and ack blobs from contextsync.
    Pull,
    /// Show live connection proof: devices, last sync, event counts, and contextsync status.
    Status,
    /// Generate the automated Daily Brief (Shipped, Commitments, Reply Debt, Opportunity Radar).
    Brief {
        #[arg(long, default_value_t = 24)]
        hours: i64,
        /// Output formatted Markdown instead of JSON.
        #[arg(long)]
        markdown: bool,
        #[arg(long)]
        token: Option<String>,
    },
}

#[derive(Subcommand)]
enum EntityCommands {
    /// List canonical entities ranked by event count.
    List {
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Merge `from_id` entity into `into_id`.
    Merge { from_id: String, into_id: String },
    /// Show recent timeline events for an entity name or alias.
    Timeline {
        name_or_alias: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum TriggerCommands {
    /// List configured triggers.
    List,
    /// Add a regex trigger (optionally appending matched events to a CSV ledger).
    Add {
        name: String,
        #[arg(long)]
        event_type: Option<String>,
        #[arg(long)]
        regex: String,
        #[arg(long)]
        csv: Option<String>,
    },
    /// Disable a trigger by ID or name.
    Disable { id_or_name: String },
}

#[derive(Subcommand)]
enum CommitmentCommands {
    /// List open commitments.
    List {
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// Mark a commitment as done.
    Done { event_id: String },
    /// Mark a commitment as dismissed.
    Dismiss { event_id: String },
}

#[derive(Subcommand)]
enum TokenCommands {
    /// Create a new scoped ACL token (plaintext printed once).
    Create {
        label: String,
        /// Profile preset: `ide` (coding context only) or `assistant` (all events).
        #[arg(long, default_value = "ide")]
        profile: String,
    },
    /// List registered ACL tokens (hashes never printed).
    List,
    /// Revoke an ACL token by label or token_id (takes effect immediately).
    Revoke { label_or_id: String },
}

fn default_db_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Sidepipe").join("sidepipe.db")
    } else {
        PathBuf::from(".sidepipe").join("sidepipe.db")
    }
}

fn local_device_id() -> String {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "local-device".into());
    format!("local-{host}")
}

fn resolve_scope(db: &SidepipeDb, token: Option<&str>) -> Result<AclScope> {
    match token {
        Some(t) => db
            .verify_acl_token(t)?
            .ok_or_else(|| anyhow::anyhow!("invalid or revoked ACL token")),
        None => Ok(AclScope::allow_all_local()),
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let db_path = cli.db.unwrap_or_else(default_db_path);
    let device_id = local_device_id();
    let platform = std::env::consts::OS;

    let mut db = SidepipeDb::open(&db_path)?;
    db.ensure_local_device(&device_id, &device_id, platform)?;

    match cli.command {
        Commands::Init => {
            println!("Initialized Sidepipe DB at {}", db_path.display());
            println!("Local device: {device_id} ({platform})");
            println!("Events stored: {}", db.event_count()?);
        }
        Commands::Ingest {
            workspace,
            chromium,
            ps_history,
            no_chromium_auto,
            no_ps_auto,
            inbox_only,
        } => {
            let mut file_states = HashMap::new();
            run_ingest_cycle(
                &mut db,
                &device_id,
                workspace.as_deref(),
                chromium.as_deref(),
                ps_history.as_deref(),
                no_chromium_auto || inbox_only,
                no_ps_auto,
                &mut file_states,
                false,
            )?;
        }
        Commands::Watch {
            interval_sec,
            workspace,
            inbox_only,
        } => {
            let sleep_dur = Duration::from_secs(interval_sec.max(30));
            let mut file_states = HashMap::new();
            println!(
                "sidepiped watch started (interval={}s, inbox_only={inbox_only}, db={})",
                sleep_dur.as_secs(),
                db_path.display()
            );
            loop {
                if let Err(e) = run_ingest_cycle(
                    &mut db,
                    &device_id,
                    workspace.as_deref(),
                    None,
                    None,
                    inbox_only,
                    false,
                    &mut file_states,
                    true,
                ) {
                    eprintln!("[watch] cycle error: {e}");
                }
                std::thread::sleep(sleep_dur);
            }
        }
        Commands::Search {
            query,
            limit,
            token,
        } => {
            let scope = resolve_scope(&db, token.as_deref())?;
            let hits = db.search_context(&query, None, limit, &scope)?;
            println!("{}", serde_json::to_string_pretty(&hits)?);
        }
        Commands::Token { action } => match action {
            TokenCommands::Create { label, profile } => {
                let (types, sources, lookback) = match profile.as_str() {
                    "ide" => (
                        vec!["visit", "artifact", "action"],
                        vec![
                            "git_shell",
                            "antigravity",
                            "browser_extension",
                            "jsonl_inbox",
                            "chromium",
                        ],
                        Some(168),
                    ),
                    "assistant" => (
                        vec!["visit", "message", "artifact", "action", "commitment"],
                        vec!["*"],
                        None,
                    ),
                    other => bail!("unknown profile '{other}' (expected 'ide' or 'assistant')"),
                };
                let plaintext = db.create_acl_token(&label, &types, &sources, lookback)?;
                println!("Created token '{label}' (profile={profile}). Save this now — only its SHA-256 hash is stored:");
                println!("{plaintext}");
            }
            TokenCommands::List => {
                for (id, label, types, sources, lookback, revoked_at) in db.list_acl_tokens()? {
                    let status = if revoked_at.is_some() {
                        "REVOKED"
                    } else {
                        "ACTIVE"
                    };
                    println!("{status}  {label} ({id})  types={types}  sources={sources}  lookback_h={lookback:?}");
                }
            }
            TokenCommands::Revoke { label_or_id } => {
                let n = db.revoke_acl_token(&label_or_id)?;
                println!("Revoked {n} token(s) matching '{label_or_id}'.");
            }
        },
        Commands::Mcp { token } => {
            mcp::run_stdio_mcp(&db, token.as_deref())?;
        }
        Commands::Wipe { minutes } => {
            let deleted = db.panic_wipe_recent(minutes)?;
            println!("Panic wipe removed {deleted} event(s) from the last {minutes} minute(s).");
        }
        Commands::Stitch => {
            let s = db.stitch_sessions()?;
            println!(
                "Stitched {} session(s) linking {} event(s). Total sessions: {}",
                s.sessions_created,
                s.events_linked,
                db.session_count()?
            );
        }
        Commands::Sessions {
            hours,
            limit,
            token,
        } => {
            let scope = resolve_scope(&db, token.as_deref())?;
            let sessions = db.get_recent_sessions(hours, limit, &scope)?;
            println!("{}", serde_json::to_string_pretty(&sessions)?);
        }
        Commands::Purge => {
            let purged = db.purge_expired()?;
            println!("Purged {purged} expired event(s).");
        }
        Commands::NativeHost => {
            run_native_messaging_host(&mut db, &device_id)?;
        }
        Commands::Commitments { action } => match action {
            CommitmentCommands::List { limit } => {
                let hits = db.list_open_commitments(limit, &AclScope::allow_all_local())?;
                println!("{}", serde_json::to_string_pretty(&hits)?);
            }
            CommitmentCommands::Done { event_id } => {
                if db.set_commitment_status(&event_id, "done")? {
                    println!("Marked commitment {event_id} as done.");
                } else {
                    bail!("commitment not found: {event_id}");
                }
            }
            CommitmentCommands::Dismiss { event_id } => {
                if db.set_commitment_status(&event_id, "dismissed")? {
                    println!("Dismissed commitment {event_id}.");
                } else {
                    bail!("commitment not found: {event_id}");
                }
            }
        },
        Commands::Serve { bind } => {
            lan_ingest::run_ingest_server(&mut db, &bind)?;
        }
        Commands::Entities { action } => match action {
            EntityCommands::List { limit } => {
                for (id, name, etype, cnt) in db.list_entities(limit)? {
                    println!("{cnt:>5}  [{etype}] {name} ({id})");
                }
            }
            EntityCommands::Merge { from_id, into_id } => {
                let moved = db.merge_entities(&from_id, &into_id)?;
                println!("Merged {from_id} -> {into_id} ({moved} event(s) reassigned).");
            }
            EntityCommands::Timeline {
                name_or_alias,
                limit,
            } => {
                let hits =
                    db.get_entity_timeline(&name_or_alias, limit, &AclScope::allow_all_local())?;
                println!("{}", serde_json::to_string_pretty(&hits)?);
            }
        },
        Commands::Triggers { action } => match action {
            TriggerCommands::List => {
                for t in db.list_triggers()? {
                    let state = if t.enabled { "ENABLED" } else { "DISABLED" };
                    println!(
                        "{state}  {} ({}) fires={} match={} action={}",
                        t.name, t.trigger_id, t.fire_count, t.match_json, t.action_json
                    );
                }
            }
            TriggerCommands::Add {
                name,
                event_type,
                regex,
                csv,
            } => {
                let id = db.add_trigger(&name, event_type.as_deref(), &regex, csv.as_deref())?;
                println!("Added trigger '{name}' ({id}).");
            }
            TriggerCommands::Disable { id_or_name } => {
                let n = db.set_trigger_enabled(&id_or_name, false)?;
                println!("Disabled {n} trigger(s) matching '{id_or_name}'.");
            }
        },
        Commands::Journal {
            hours,
            limit,
            token,
        } => {
            let scope = resolve_scope(&db, token.as_deref())?;
            let entries = db.build_journal(hours, limit, &scope)?;
            println!("{}", serde_json::to_string_pretty(&entries)?);
        }
        Commands::Pair { relay } => {
            let cfg_path = contextsync::default_config_path();
            let cfg = contextsync::generate_and_save_pairing(&relay, &cfg_path)?;
            let pair_uri = format!(
                "sidepipe://pair?url={}&mailbox={}&token={}&key={}",
                cfg.relay_url, cfg.mailbox_id, cfg.auth_token, cfg.e2ee_key_hex
            );
            // Auto-copy to Windows clipboard when available for zero-typing pairing.
            if cfg!(windows) {
                use std::io::Write;
                if let Ok(mut child) = std::process::Command::new("clip")
                    .stdin(std::process::Stdio::piped())
                    .spawn()
                {
                    if let Some(mut stdin) = child.stdin.take() {
                        let _ = stdin.write_all(pair_uri.as_bytes());
                    }
                    let _ = child.wait();
                }
            }
            println!("Saved contextsync pairing config to {}", cfg_path.display());
            println!("One-tap pairing URI (auto-copied to clipboard):");
            println!("{pair_uri}");
        }
        Commands::Pull => {
            let cfg_path = contextsync::default_config_path();
            let cfg = contextsync::load_config(&cfg_path)?;
            let (blobs, inserted, dropped, redactions) =
                contextsync::pull_and_ingest(&mut db, &cfg)?;
            println!(
                "contextsync pull: blobs={blobs} inserted={inserted} dropped_noise={dropped} redactions={redactions}"
            );
        }
        Commands::Status => {
            println!("Sidepipe DB : {}", db_path.display());
            println!("Events      : {}", db.event_count()?);
            println!("Sessions    : {}", db.session_count()?);
            let cs_cfg = contextsync::default_config_path();
            if cs_cfg.exists() {
                if let Ok(cfg) = contextsync::load_config(&cs_cfg) {
                    println!(
                        "Relay       : {} (mailbox={})",
                        cfg.relay_url, cfg.mailbox_id
                    );
                    match contextsync::pull_and_ingest(&mut db, &cfg) {
                        Ok((b, i, d, r)) => println!(
                            "Relay pull  : OK (blobs={b} inserted={i} dropped={d} redacted={r})"
                        ),
                        Err(e) => println!("Relay pull  : ERR ({e})"),
                    }
                }
            } else {
                println!("Relay       : not paired (run `sidepiped pair`)");
            }
            println!("Devices:");
            for (id, platform, cnt, latest_ms) in db.device_status_rows()? {
                println!("  {id} [{platform}] events={cnt} last_ingested_ms={latest_ms}");
            }
        }
        Commands::Brief {
            hours,
            markdown,
            token,
        } => {
            let scope = resolve_scope(&db, token.as_deref())?;
            let brief = db.build_daily_brief(hours, &scope)?;
            if markdown {
                print!("{}", sidepipe_core::brief::format_brief_markdown(&brief));
            } else {
                println!("{}", serde_json::to_string_pretty(&brief)?);
            }
        }
    }

    Ok(())
}

fn run_native_messaging_host(db: &mut SidepipeDb, device_id: &str) -> Result<()> {
    use serde_json::json;
    use sidepipe_core::{now_ms, AdapterEmitBatch, NormalizedEvent};
    use std::io::{self, Read, Write};

    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();

    loop {
        let mut len_buf = [0u8; 4];
        match stdin.read_exact(&mut len_buf) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        let msg_len = u32::from_le_bytes(len_buf) as usize;
        if msg_len == 0 || msg_len > 16 * 1024 * 1024 {
            bail!("invalid native messaging payload length: {msg_len}");
        }
        let mut payload = vec![0u8; msg_len];
        stdin.read_exact(&mut payload)?;

        let resp = match serde_json::from_slice::<serde_json::Value>(&payload) {
            Ok(val) => {
                let raw_events = val
                    .get("events")
                    .cloned()
                    .unwrap_or_else(|| serde_json::Value::Array(vec![]));
                match serde_json::from_value::<Vec<NormalizedEvent>>(raw_events) {
                    Ok(events) => {
                        let batch = AdapterEmitBatch {
                            contract_version: "adapter-v1".into(),
                            adapter_id: "browser_extension".into(),
                            source_id: "browser_extension.bridge".into(),
                            collected_at: now_ms(),
                            new_cursor: json!({ "last_push_at": now_ms() }),
                            dropped_noise_count: 0,
                            events,
                        };
                        match db.ingest_batch(device_id, &batch) {
                            Ok(s) => {
                                let _ = db.stitch_sessions();
                                json!({
                                    "ok": true,
                                    "inserted": s.inserted,
                                    "duplicates": s.duplicates,
                                    "dropped": s.dropped_noise,
                                    "redactions": s.redactions
                                })
                            }
                            Err(e) => json!({ "ok": false, "error": e.to_string() }),
                        }
                    }
                    Err(e) => json!({ "ok": false, "error": format!("invalid events: {e}") }),
                }
            }
            Err(e) => json!({ "ok": false, "error": format!("invalid json: {e}") }),
        };

        let out_bytes = serde_json::to_vec(&resp)?;
        stdout.write_all(&(out_bytes.len() as u32).to_le_bytes())?;
        stdout.write_all(&out_bytes)?;
        stdout.flush()?;
    }

    Ok(())
}

fn file_signature(path: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Some((meta.len(), mtime))
}

#[allow(clippy::too_many_arguments)]
fn run_ingest_cycle(
    db: &mut SidepipeDb,
    device_id: &str,
    workspace: Option<&Path>,
    chromium: Option<&Path>,
    ps_history: Option<&Path>,
    skip_chromium_auto: bool,
    no_ps_auto: bool,
    file_states: &mut HashMap<PathBuf, (u64, u128)>,
    only_if_changed: bool,
) -> Result<()> {
    let mut total_inserted = 0usize;
    let mut total_redactions = 0usize;
    let mut total_dropped = 0usize;

    // 0. Defender-friendly JSONL inbox (always safe, never touches browser User Data)
    let inbox_dir = adapters::jsonl_inbox::default_inbox_dir();
    if let Ok((batch, files)) =
        adapters::jsonl_inbox::collect_jsonl_inbox("jsonl_inbox.default", &inbox_dir)
    {
        if files > 0 || !batch.events.is_empty() {
            let s = db.ingest_batch(device_id, &batch)?;
            println!(
                "[jsonl_inbox.default] files={files} received={} inserted={} dup={} dropped={} redacted={}",
                s.received, s.inserted, s.duplicates, s.dropped_noise, s.redactions
            );
            total_inserted += s.inserted;
            total_redactions += s.redactions;
            total_dropped += s.dropped_noise;
        }
    }

    // 1. Chromium History (skipped completely when `--inbox-only` is set)
    let mut chromium_targets: Vec<(String, String, PathBuf)> = Vec::new();
    if let Some(p) = chromium {
        chromium_targets.push((
            "chromium.history.custom".into(),
            "chromium".into(),
            p.to_path_buf(),
        ));
    } else if !skip_chromium_auto {
        for (browser, path) in adapters::chromium::default_chromium_history_paths() {
            if path.exists() {
                chromium_targets.push((
                    format!("chromium.history.{browser}"),
                    browser.to_string(),
                    path,
                ));
            }
        }
    }
    for (source_id, browser, path) in chromium_targets {
        if only_if_changed {
            if let Some(sig) = file_signature(&path) {
                if file_states.get(&path) == Some(&sig) {
                    continue;
                }
                file_states.insert(path.clone(), sig);
            }
        }
        let cursor = db.get_cursor(&source_id)?;
        match adapters::chromium::collect_chromium_history(
            &source_id, &browser, &path, &cursor, 500,
        ) {
            Ok(batch) => {
                let s = db.ingest_batch(device_id, &batch)?;
                println!(
                    "[{source_id}] received={} inserted={} dup={} dropped={} redacted={}",
                    s.received, s.inserted, s.duplicates, s.dropped_noise, s.redactions
                );
                total_inserted += s.inserted;
                total_redactions += s.redactions;
                total_dropped += s.dropped_noise;
            }
            Err(e) => eprintln!("[{source_id}] skipped: {e}"),
        }
    }

    // 2. PowerShell history
    let ps_target = ps_history.map(|p| p.to_path_buf()).or_else(|| {
        if no_ps_auto {
            None
        } else {
            adapters::git_shell::default_powershell_history_path()
        }
    });
    if let Some(path) = ps_target {
        if path.exists() {
            let changed = if only_if_changed {
                match file_signature(&path) {
                    Some(sig) if file_states.get(&path) == Some(&sig) => false,
                    Some(sig) => {
                        file_states.insert(path.clone(), sig);
                        true
                    }
                    None => true,
                }
            } else {
                true
            };
            if changed {
                let source_id = "git_shell.powershell";
                let cursor = db.get_cursor(source_id)?;
                match adapters::git_shell::collect_powershell_history(
                    source_id, &path, &cursor, 250,
                ) {
                    Ok(batch) => {
                        let s = db.ingest_batch(device_id, &batch)?;
                        println!(
                            "[{source_id}] received={} inserted={} dup={} dropped={} redacted={}",
                            s.received, s.inserted, s.duplicates, s.dropped_noise, s.redactions
                        );
                        total_inserted += s.inserted;
                        total_redactions += s.redactions;
                        total_dropped += s.dropped_noise;
                    }
                    Err(e) => eprintln!("[{source_id}] skipped: {e}"),
                }
            }
        }
    }

    // 3. Git reflog
    if let Some(repo) = workspace {
        let source_id = "git_shell.reflog";
        let cursor = db.get_cursor(source_id)?;
        let batch = adapters::git_shell::collect_git_reflog(source_id, repo, &cursor)?;
        if !batch.events.is_empty() || !only_if_changed {
            let s = db.ingest_batch(device_id, &batch)?;
            println!(
                "[{source_id}] received={} inserted={} dup={} dropped={} redacted={}",
                s.received, s.inserted, s.duplicates, s.dropped_noise, s.redactions
            );
            total_inserted += s.inserted;
            total_redactions += s.redactions;
            total_dropped += s.dropped_noise;
        }
    }

    // 4. contextsync E2EE relay pull (if paired via `sidepiped pair`)
    let cs_cfg_path = contextsync::default_config_path();
    if cs_cfg_path.exists() {
        if let Ok(cfg) = contextsync::load_config(&cs_cfg_path) {
            match contextsync::pull_and_ingest(db, &cfg) {
                Ok((blobs, inserted, dropped, redacted)) if blobs > 0 || !only_if_changed => {
                    println!(
                        "[contextsync.relay] blobs={blobs} inserted={inserted} dropped={dropped} redacted={redacted}"
                    );
                    total_inserted += inserted;
                    total_dropped += dropped;
                    total_redactions += redacted;
                }
                Ok(_) => {}
                Err(e) => eprintln!("[contextsync.relay] skipped: {e}"),
            }
        }
    }

    // 5. Antigravity conversation summaries (replaces VS Code state.vscdb for Antigravity-first workflows)
    if let Some(agy_db) = adapters::antigravity::default_antigravity_summaries_db() {
        if agy_db.exists() {
            let changed = if only_if_changed {
                match file_signature(&agy_db) {
                    Some(sig) if file_states.get(&agy_db) == Some(&sig) => false,
                    Some(sig) => {
                        file_states.insert(agy_db.clone(), sig);
                        true
                    }
                    None => true,
                }
            } else {
                true
            };
            if changed {
                let source_id = "antigravity.conversations";
                let cursor = db.get_cursor(source_id)?;
                match adapters::antigravity::collect_antigravity_summaries(
                    source_id, &agy_db, &cursor, 200,
                ) {
                    Ok(batch) => {
                        let s = db.ingest_batch(device_id, &batch)?;
                        println!(
                            "[{source_id}] received={} inserted={} dup={} dropped={} redacted={}",
                            s.received, s.inserted, s.duplicates, s.dropped_noise, s.redactions
                        );
                        total_inserted += s.inserted;
                        total_redactions += s.redactions;
                        total_dropped += s.dropped_noise;
                    }
                    Err(e) => eprintln!("[{source_id}] skipped: {e}"),
                }
            }
        }
    }

    if total_inserted > 0 || !only_if_changed {
        let stitch = db.stitch_sessions()?;
        let purged = db.purge_expired()?;
        println!(
            "Total: inserted={total_inserted} dropped_noise={total_dropped} redactions={total_redactions} stitched_sessions={} linked_events={} purged_expired={purged} total_events={} total_sessions={}",
            stitch.sessions_created,
            stitch.events_linked,
            db.event_count()?,
            db.session_count()?
        );
    }
    Ok(())
}
