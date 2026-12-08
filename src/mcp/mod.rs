//! `loxli mcp`: the Model Context Protocol server.
//!
//! Built on rmcp, the official Rust SDK. Speaks MCP 2026-07-28 (stateless
//! `server/discover` lifecycle, multi-round-trip requests, cache hints) and
//! every earlier revision back to 2024-11-05 over stdio. stdout carries protocol
//! messages only; diagnostics go to stderr. Design: `docs/design-mcp.md`.

mod config_tools;
mod live;
mod ops;
pub mod profile;
mod server;

use anyhow::Result;
use clap::{Args, Subcommand};
use rmcp::ServiceExt;
use serde_json::{Value, json};

use crate::run_context::RunContext;

pub use profile::Profile;
pub use server::LoxMcp;

/// Server policy, fixed at startup. The model cannot change it.
#[derive(Debug, Clone, Default)]
pub struct ServerOptions {
    /// Only read tools are listed and callable.
    pub read_only: bool,
    /// Skip the user confirmation for high-risk actions (doors, gates, alarm,
    /// and controls on the `confirm:` list in the config).
    pub allow_risky: bool,
    /// Expose `send_command` for raw Loxone commands.
    pub allow_raw: bool,
    /// Force every action to be a dry run (global `--dry-run`).
    pub dry_run: bool,
    /// Tools and controls the server may not use (`--profile`).
    pub profile: Option<std::sync::Arc<Profile>>,
}

/// Run the server on stdio until the client disconnects.
pub fn serve_stdio(opts: ServerOptions) -> Result<()> {
    eprintln!(
        "loxli mcp {}: serving on stdio (mode: {}{}{}{})",
        env!("CARGO_PKG_VERSION"),
        if opts.read_only {
            "read-only"
        } else if opts.allow_risky {
            "allow-risky"
        } else {
            "confirm-risky"
        },
        if opts.allow_raw { ", allow-raw" } else { "" },
        if opts.dry_run { ", dry-run" } else { "" },
        opts.profile
            .as_ref()
            .map(|p| format!(", profile: {}", p.name))
            .unwrap_or_default(),
    );
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async {
        let service = LoxMcp::new(opts)
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|e| anyhow::anyhow!("MCP session failed to start: {}", e))?;
        service.waiting().await?;
        anyhow::Ok(())
    })
}

// ── CLI ───────────────────────────────────────────────────────────────────────

/// Command line for an MCP client to launch this server.
fn launch_args(opts: &ServerOptions) -> (String, Vec<String>) {
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "loxli".to_string());
    let mut args = Vec::new();
    if let Some(ctx) = crate::config::ctx_override() {
        args.push("--ctx".to_string());
        args.push(ctx);
    }
    args.push("mcp".to_string());
    args.push("serve".to_string());
    if opts.read_only {
        args.push("--read-only".to_string());
    }
    if opts.allow_risky {
        args.push("--allow-risky".to_string());
    }
    if opts.allow_raw {
        args.push("--allow-raw".to_string());
    }
    if let Some(p) = &opts.profile {
        args.push("--profile".to_string());
        args.push(p.name.clone());
    }
    (exe, args)
}

/// Safety policy of the MCP server, fixed at startup.
#[derive(Args, Clone)]
pub(crate) struct McpPolicy {
    /// Expose read tools only (no actions)
    #[arg(long, conflicts_with_all = ["allow_risky", "allow_raw"])]
    read_only: bool,
    /// Run high-risk actions (doors, gates, alarm, user changes, the `confirm:` list) without asking the user to confirm
    #[arg(long)]
    allow_risky: bool,
    /// Expose the send_command tool for raw Loxone commands
    #[arg(long)]
    allow_raw: bool,
    /// Hide the tools and controls this profile denies (built in: no-access-control; default: the config's mcp_profile)
    #[arg(long, env = "LOX_MCP_PROFILE", value_name = "NAME")]
    profile: Option<String>,
}

impl McpPolicy {
    pub(crate) fn options(&self, dry_run: bool) -> Result<ServerOptions> {
        Ok(ServerOptions {
            read_only: self.read_only,
            allow_risky: self.allow_risky,
            allow_raw: self.allow_raw,
            dry_run,
            profile: load_profile(self.profile.as_deref())?.map(std::sync::Arc::new),
        })
    }
}

/// The profile named by `--profile`/`LOX_MCP_PROFILE`, else the config's
/// `mcp_profile`. Without a name and without a readable config, none: the
/// server then starts as before and reports a missing config per tool call.
fn load_profile(name: Option<&str>) -> Result<Option<Profile>> {
    let name = name.map(str::trim).filter(|n| !n.is_empty());
    let cfg = crate::config::Config::load();
    let (name, defined) = match (name, cfg) {
        (Some(n), Ok(cfg)) => (n.to_string(), cfg.mcp_profiles),
        // a built-in profile needs no config
        (Some(n), Err(_)) if profile::builtin_names().contains(&n) => {
            (n.to_string(), Default::default())
        }
        (Some(n), Err(e)) => {
            return Err(e.context(format!(
                "Cannot read MCP profile '{}' from the loxli config",
                n
            )));
        }
        (None, Ok(cfg)) => match cfg.mcp_profile {
            Some(n) if !n.trim().is_empty() => (n.trim().to_string(), cfg.mcp_profiles),
            _ => return Ok(None),
        },
        (None, Err(_)) => return Ok(None),
    };
    Profile::resolve(&name, &defined).map(Some)
}

#[derive(Subcommand)]
pub(crate) enum McpCmd {
    /// Run the MCP server on stdio (launched by the MCP client)
    Serve {
        #[command(flatten)]
        policy: McpPolicy,
    },
    /// Print ready-to-paste MCP client configuration
    Config {
        #[command(flatten)]
        policy: McpPolicy,
    },
    /// List the tools the server exposes under a policy
    #[command(alias = "list")]
    Tools {
        #[command(flatten)]
        policy: McpPolicy,
    },
}

pub fn cmd_mcp(ctx: &RunContext, action: McpCmd) -> Result<()> {
    match action {
        McpCmd::Serve { policy } => serve_stdio(policy.options(ctx.dry_run)?),
        McpCmd::Config { policy } => {
            let (exe, args) = launch_args(&policy.options(false)?);
            let snippet = json!({
                "mcpServers": { "loxone": { "command": exe, "args": args } }
            });
            if ctx.json {
                println!("{}", serde_json::to_string_pretty(&snippet)?);
            } else {
                let shell_args: Vec<String> = args
                    .iter()
                    .map(|a| crate::actions::shell_quote(a))
                    .collect();
                println!(
                    "Claude Desktop, Cursor & other JSON-configured clients\n\
                     (add to the client's MCP config, e.g. claude_desktop_config.json):\n"
                );
                println!("{}\n", serde_json::to_string_pretty(&snippet)?);
                println!("Claude Code:\n");
                println!(
                    "  claude mcp add loxone -- {} {}",
                    crate::actions::shell_quote(&exe),
                    shell_args.join(" ")
                );
            }
            Ok(())
        }
        McpCmd::Tools { policy } => {
            let mut defs: Vec<Value> = LoxMcp::new(policy.options(false)?)
                .tools()
                .into_iter()
                .map(|t| serde_json::to_value(t).unwrap_or_default())
                .collect();
            let kind = |t: &Value| {
                let ann = &t["annotations"];
                if ann["readOnlyHint"].as_bool() == Some(true) {
                    "read"
                } else if ann["destructiveHint"].as_bool() == Some(true) {
                    "risky"
                } else {
                    "action"
                }
            };
            let rank = |t: &Value| match kind(t) {
                "read" => 0,
                "action" => 1,
                _ => 2,
            };
            defs.sort_by_key(|t| (rank(t), t["name"].as_str().unwrap_or("").to_string()));
            if ctx.json {
                println!("{}", serde_json::to_string_pretty(&defs)?);
            } else {
                if !ctx.no_header {
                    println!("{:<18} {:<8} DESCRIPTION", "TOOL", "KIND");
                    println!("{}", "─".repeat(90));
                }
                for t in &defs {
                    let desc = t["description"].as_str().unwrap_or("");
                    let first = desc.split(". ").next().unwrap_or(desc);
                    println!(
                        "{:<18} {:<8} {}",
                        t["name"].as_str().unwrap_or("?"),
                        kind(t),
                        first.trim_end_matches('.')
                    );
                }
                if !ctx.quiet {
                    println!("\n{} tools", defs.len());
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests;
