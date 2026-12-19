//! Ryter CLI. `--version` must not open config, keyring, or the network.

use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc;

use clap::{CommandFactory, Parser, Subcommand};

mod headless;
use ryter_core::config::{self, resolve_secret};
use ryter_core::ids::ConnectionId;
use ryter_core::llm::http_provider;
use ryter_core::sandbox::{self, SandboxProfile};
use ryter_core::session::Session;
use ryter_core::spend::{PriceBook, format_usd};
use ryter_core::tools::ToolContext;
use ryter_core::{Agent, AgentEvent, Error, HookSet, Provider, Role, VERSION};

mod json_out;
mod mcp_env;

#[derive(Parser)]
#[command(
    name = "ryter",
    version = VERSION,
    about = "Ryter — terminal AI coding harness",
    disable_help_subcommand = true
)]
struct Cli {
    /// Headless prompt (one turn, then exit). `-p -` reads it from stdin;
    /// with a prompt given here, what is piped into stdin goes with it as
    /// context.
    #[arg(short = 'p', long = "prompt")]
    prompt: Option<String>,

    /// Headless, with the prompt read from this file (as `-p`).
    #[arg(long = "prompt-file", value_name = "PATH", conflicts_with = "prompt")]
    prompt_file: Option<std::path::PathBuf>,

    /// Leave stdin unread (with `-p <text>` or `--prompt-file`): nothing
    /// piped goes with the prompt, and a pipe the caller keeps open isn't
    /// waited on.
    #[arg(long = "no-stdin")]
    no_stdin: bool,

    /// Continue this session (id or unique prefix) headless. It must be
    /// one of this directory's.
    #[arg(long = "resume", value_name = "ID", conflicts_with = "resume")]
    resume_id: Option<String>,

    /// Refuse what this pattern matches, for this run only (with `-p`;
    /// repeatable): a command pattern as `[permissions.bash]` takes it
    /// (`"git push*"`), or `edit` for the project's files. It only
    /// narrows: no rule or flag opens it again.
    #[arg(long = "deny", value_name = "PATTERN")]
    deny: Vec<String>,

    /// Connect no MCP server for this run (with `-p`). Without it, `-p`
    /// connects the servers in ~/.ryter/mcp.toml, as the TUI does.
    #[arg(long = "no-mcp", conflicts_with = "mcp_config")]
    no_mcp: bool,

    /// Connect the MCP servers in this file instead of ~/.ryter/mcp.toml's
    /// and a trusted project's own (with `-p`): TOML, `[servers.<name>]`
    /// with a `command` and `args`, as mcp.toml holds them.
    #[arg(long = "mcp-config", value_name = "FILE")]
    mcp_config: Option<std::path::PathBuf>,

    /// Let an MCP tool run without a person's yes, for this run (with `-p`;
    /// repeatable): `server:tool` for one tool, `server` for its tools but
    /// the ones it marks destructive. Headless, a tool its server marks
    /// read-only needs it too. Nothing else answers an MCP tool's question
    /// headless; --always-approve doesn't, --yolo does.
    #[arg(
        long = "allow-mcp",
        value_name = "SERVER[:TOOL]",
        conflicts_with = "no_mcp"
    )]
    allow_mcp: Vec<String>,

    /// The final answer must be JSON matching this JSON Schema (with `-p`).
    /// A mismatch is told to the model once; still wrong, the run exits 9.
    #[arg(long = "output-schema", value_name = "FILE")]
    output_schema: Option<std::path::PathBuf>,

    /// An image (PNG, JPEG, GIF, WebP) or PDF sent with the prompt (with
    /// `-p`; repeat for several). A model that can't take it refuses the
    /// turn, and nothing is sent.
    #[arg(long = "image", value_name = "PATH")]
    images: Vec<std::path::PathBuf>,

    /// NDJSON AgentEvent stream on stdout (with `-p`).
    #[arg(long)]
    json: bool,

    /// Continue the latest session in this directory (with `-p`).
    #[arg(short = 'c', long = "continue")]
    resume: bool,

    /// build | plan | auto. With `-p` the default is build, or the
    /// mode a continued session was left in; the TUI and the window open
    /// in `[ui] start_in`, auto unless it says otherwise. Auto plans and
    /// builds on its own. `--hat`, the flag's
    /// name until 0.47, still works.
    #[arg(long = "mode", alias = "hat", value_name = "MODE")]
    hat: Option<String>,

    /// Treat Ask as Allow. Deny still wins.
    #[arg(long)]
    always_approve: bool,

    /// A yes to every question, writes outside the project and to the
    /// project's .env included. What is refused stays refused.
    #[arg(long)]
    yolo: bool,

    /// Model rounds one message may use, for this run (`[limits] rounds`;
    /// 0 lifts the cap).
    #[arg(long)]
    rounds: Option<u32>,

    /// Connection name.
    #[arg(long)]
    connection: Option<String>,

    /// Model id.
    #[arg(short = 'm', long)]
    model: Option<String>,

    /// Landlock profile: off, workspace, read-only. Default from config (`off`).
    #[arg(long)]
    sandbox: Option<String>,

    /// Don't remember this connection and model as the next run's route
    /// (with `-p`; the bench runs its tasks this way).
    #[arg(long)]
    no_remember: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Print the version and exit.
    Version,
    /// Install the latest release, if it is newer, after checking its
    /// signature and checksum. Restart Ryter to use it.
    Update {
        /// Only say whether a newer release is out.
        #[arg(long)]
        check: bool,
    },
    /// Print spend for a session (default: latest in this directory).
    Spend {
        /// Session id.
        session: Option<String>,
        /// This project (its git repository) across every session.
        #[arg(long)]
        project: bool,
        /// One JSON object on stdout (docs/guide.md, "JSON output").
        #[arg(long)]
        json: bool,
    },
    /// MCP: the outbound servers in ~/.ryter/mcp.toml (add, list,
    /// remove), the inbound server, or the echo helper.
    Mcp {
        #[command(subcommand)]
        cmd: McpCmd,
    },
    /// Inbound MCP on a unix socket or TCP (attach / daemon).
    Serve {
        /// Unix socket path (default `~/.ryter/ryter.sock`).
        #[arg(long)]
        socket: Option<std::path::PathBuf>,
        /// TCP bind address, e.g. `127.0.0.1:8765`.
        #[arg(long)]
        bind: Option<String>,
        /// Shared secret for TCP (`initialize.params.token`). Or `RYTER_MCP_TOKEN`.
        #[arg(long)]
        token: Option<String>,
        /// Allow binding `0.0.0.0` / `::`.
        #[arg(long = "i-mean-it")]
        i_mean_it: bool,
    },
    /// Check tty, keys, spend catalog, Landlock, and whether the
    /// connection a session starts on answers (one request, no key).
    Doctor {
        /// One JSON object on stdout: the report the window's Doctor
        /// sheet draws (docs/guide.md, "JSON output").
        #[arg(long)]
        json: bool,
    },
    /// Trust this directory's `.ryter/` overlay (skills, hooks, project config).
    Trust,
    /// Run the bench's tasks on a model and report tasks solved per dollar.
    /// Each task runs in a fresh copy in build mode, is scored by its
    /// hidden tests, and costs what the model charges; the table goes to
    /// `~/.ryter/bench/`.
    Bench {
        /// standard | hard; every task when absent.
        #[arg(long)]
        level: Option<String>,
        /// One task by name; repeatable.
        #[arg(long = "task")]
        tasks: Vec<String>,
        /// Connection name (default: the last used, or the config's).
        #[arg(long)]
        connection: Option<String>,
        /// Model id (default: the connection's); repeatable, to compare
        /// models on the same tasks. `connection=model` names another
        /// connection for that one.
        #[arg(short = 'm', long = "model")]
        models: Vec<String>,
        /// Seconds per task.
        #[arg(long, default_value_t = 600)]
        timeout: u64,
        /// Run every model this many times on the same tasks, to see how
        /// far its runs agree (1–10).
        #[arg(long, default_value_t = 1)]
        repeat: usize,
        /// The build mode's sandbox: off, workspace (default on Linux), read-only.
        #[arg(long)]
        sandbox: Option<String>,
        /// Where to write the run (default: a dated folder under `~/.ryter/bench/`).
        #[arg(long)]
        output: Option<std::path::PathBuf>,
        /// List the tasks and exit.
        #[arg(long)]
        list: bool,
    },
    /// The process a bench task's build mode runs under; `ryter bench` starts
    /// it with the mode's command line. It ends the mode's whole tree when
    /// the mode ends or its stdin closes, and exits with the mode's code.
    #[command(hide = true, name = "bench-lead")]
    BenchLead {
        #[arg(
            trailing_var_arg = true,
            allow_hyphen_values = true,
            required = true,
            num_args = 1..
        )]
        command: Vec<String>,
    },
    /// List sessions for this directory, or export one.
    Sessions {
        /// The list as one JSON object on stdout (docs/guide.md, "JSON
        /// output").
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        cmd: Option<SessionsCmd>,
    },
    /// What Ryter keeps for this project, and what each cleanup would
    /// remove. Reads only: `/storage` in the TUI does the cleanup.
    Storage {
        /// One JSON object on stdout (docs/guide.md, "JSON output").
        #[arg(long)]
        json: bool,
    },
    /// Open the TUI on a saved session (`latest` if omitted).
    Resume {
        /// Session id or unique prefix.
        id: Option<String>,
    },
    /// List or configure BYOK connections.
    Connections {
        /// The list as one JSON object on stdout (docs/guide.md, "JSON
        /// output").
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        cmd: Option<ConnCmd>,
    },
    /// List models on a connection (default: last-used).
    Models {
        /// Connection name.
        connection: Option<String>,
        /// One JSON object on stdout (docs/guide.md, "JSON output").
        #[arg(long)]
        json: bool,
    },
    /// Print a completion script for a shell: bash, zsh, fish, elvish or
    /// powershell. docs/guide.md says where each goes.
    Completions {
        /// The shell.
        shell: clap_complete::Shell,
    },
    /// Print Ryter's manual page (roff), for `man`:
    /// `ryter man > ~/.local/share/man/man1/ryter.1`.
    Man,
}

#[derive(Subcommand)]
enum SessionsCmd {
    /// Write a session out, locally only: a readable transcript (md) or
    /// its raw messages (json). Tool output in it may hold secrets.
    Export {
        /// Session id or unique prefix.
        id: String,
        /// md (default) or json.
        #[arg(long, default_value = "md")]
        format: String,
        /// Write to this file (readable by you alone) instead of stdout.
        /// A file already there is refused unless --force.
        #[arg(short = 'o', long = "output")]
        output: Option<std::path::PathBuf>,
        /// With -o: write over a file already there.
        #[arg(long, requires = "output")]
        force: bool,
    },
}

#[derive(Subcommand)]
enum ConnCmd {
    /// Store an API key (keyring, or ~/.ryter/keys/<name>).
    SetKey {
        /// Connection name (`spacexsi`, `openrouter`, …).
        name: String,
    },
    /// Add a user connection (`~/.ryter/connections.toml`).
    Add {
        /// Name (`local`, `work`, …).
        name: String,
        /// Kind: spacexsi, openrouter, anthropic, openai, openai_compat (any
        /// server speaking chat completions), or a local server: ollama,
        /// lmstudio, llamacpp (no key needed, no API cost).
        #[arg(long)]
        kind: String,
        /// Override the template base URL.
        #[arg(long)]
        base_url: Option<String>,
        /// Default model id.
        #[arg(long)]
        model: Option<String>,
    },
    /// Remove a user connection (built-ins stay).
    Remove {
        /// Name.
        name: String,
    },
    /// List models (needs a key).
    Test {
        /// Connection name.
        name: String,
    },
}

#[derive(Subcommand)]
enum McpCmd {
    /// Add an outbound MCP server to ~/.ryter/mcp.toml (owner-only):
    /// `ryter mcp add github --env GITHUB_TOKEN -- npx -y @modelcontextprotocol/server-github`.
    /// A session started after this connects it; a running one, at `/mcp`.
    Add {
        /// Its name: letters, digits, `-` and `_`, no `__`.
        name: String,
        /// An environment variable it is started with; repeatable. API
        /// keys are not passed on otherwise. A bare `KEY` takes the value
        /// of the environment variable KEY when it is set, else a line of
        /// stdin (typed hidden on a terminal; one line per bare KEY, in
        /// order). `KEY=VALUE` works too, but leaves the value in the
        /// process list and your shell history.
        #[arg(long = "env", value_name = "KEY[=VALUE]")]
        env: Vec<String>,
        /// Seconds a tool call may run (default 120).
        #[arg(long)]
        timeout: Option<u64>,
        /// Add it turned off.
        #[arg(long)]
        disabled: bool,
        /// Replace a server of the same name.
        #[arg(long)]
        replace: bool,
        /// The command and its arguments, after `--`.
        #[arg(last = true, required = true, num_args = 1.., value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// List the outbound MCP servers: name, on or off, command, and the
    /// names of the env variables it gets (never their values).
    List {
        /// One JSON object on stdout (docs/guide.md, "JSON output").
        #[arg(long)]
        json: bool,
    },
    /// Remove an outbound MCP server from ~/.ryter/mcp.toml.
    Remove {
        /// Its name.
        name: String,
    },
    /// Speak MCP on stdio (other agents spawn this).
    Serve,
    /// Tiny echo MCP server for tests.
    Echo,
}

/// The hat a headless run (`-p`) is in: the one asked for, else the one a
/// continued session was left in, else build. `[ui] start_hat` is for the
/// TUI: a script that calls `ryter -p` expects the work done.
fn headless_hat(asked: Option<Role>, left_in: Option<Role>) -> Role {
    asked.unwrap_or_else(|| left_in.map_or(Role::Build, Role::hat))
}

/// `--mode` for the TUI: the mode to open in, over `[ui] start_in`, and
/// whether that is auto.
fn tui_hat(hat: Option<&str>) -> Result<Option<(Role, bool)>, Error> {
    match hat {
        Some("crew" | "lead") => Err(Error::Config(
            "crew mode was removed: --mode takes build, plan or auto".into(),
        )),
        Some(h) => Ok(Some(ryter_core::role::parse_choice(h)?)),
        None => Ok(None),
    }
}

fn main() -> ExitCode {
    // sudo runs the askpass link for a root command the user approved:
    // `~/.ryter/bin/ryter-askpass`, which is this binary by another name.
    #[cfg(unix)]
    if std::env::args_os()
        .next()
        .and_then(|a| {
            std::path::Path::new(&a)
                .file_name()
                .map(|n| n == ryter_core::sudo::HELPER_NAME)
        })
        .unwrap_or(false)
    {
        return ExitCode::from(ryter_core::sudo::helper_main() as u8);
    }
    // A panic writes a crash file to ~/.ryter/logs (the TUI's own run
    // also puts the terminal back first).
    ryter_core::diag::crash::install(&config::home_dir(), "cli");
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Version) => {
            println!("ryter {VERSION}");
            ExitCode::SUCCESS
        }
        Some(Command::Update { check }) => match update_cmd(check) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("ryter update: {e}");
                ExitCode::from(1)
            }
        },
        None if cli.prompt.is_none() && cli.prompt_file.is_none() => {
            if !cli.images.is_empty() {
                eprintln!("ryter: --image goes with -p; in the TUI, /attach <path>");
                return ExitCode::from(1);
            }
            if let Some(flag) = headless_only(&cli) {
                eprintln!("ryter: {flag} goes with -p");
                return ExitCode::from(1);
            }
            if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                eprintln!("ryter: not a tty (use -p for headless, --version for version)");
                return ExitCode::from(1);
            }
            let hat = match tui_hat(cli.hat.as_deref()) {
                Ok(hat) => hat,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::from(1);
                }
            };
            match ryter_tui::run(ryter_tui::TuiOpts {
                always_approve: cli.always_approve,
                yolo: cli.yolo,
                rounds: cli.rounds,
                connection: cli.connection,
                model: cli.model,
                sandbox: cli.sandbox,
                session: None,
                hat,
            }) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(1)
                }
            }
        }
        Some(Command::Spend {
            project: true,
            json,
            ..
        }) => match project_spend_cmd(json) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Some(Command::Spend { session, json, .. }) => match spend_cmd(session.as_deref(), json) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Some(Command::Mcp { cmd }) => match mcp_cmd(cmd) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Some(Command::Serve {
            socket,
            bind,
            token,
            i_mean_it,
        }) => match serve_cmd(socket, bind, token, i_mean_it) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Some(Command::Connections { json, cmd }) => match connections_cmd(cmd, json) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Some(Command::Models { connection, json }) => match models_cmd(connection.as_deref(), json)
        {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Some(Command::Sessions {
            json: true,
            cmd: Some(_),
        }) => {
            eprintln!("ryter sessions: --json is for the list; an export takes --format json");
            ExitCode::from(1)
        }
        Some(Command::Sessions {
            cmd:
                Some(SessionsCmd::Export {
                    id,
                    format,
                    output,
                    force,
                }),
            ..
        }) => match export_cmd(&id, &format, output.as_deref(), force) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Some(Command::Sessions { cmd: None, json }) => match sessions_cmd(json) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Some(Command::Storage { json }) => match storage_cmd(json) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Some(Command::Resume { id }) => {
            if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                eprintln!("ryter resume: not a tty");
                return ExitCode::from(1);
            }
            let hat = match tui_hat(cli.hat.as_deref()) {
                Ok(hat) => hat,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::from(1);
                }
            };
            match ryter_tui::run(ryter_tui::TuiOpts {
                always_approve: cli.always_approve,
                yolo: cli.yolo,
                rounds: cli.rounds,
                connection: cli.connection,
                model: cli.model,
                sandbox: cli.sandbox,
                session: Some(id.unwrap_or_else(|| "latest".into())),
                hat,
            }) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(1)
                }
            }
        }
        Some(Command::Trust) => match trust_cmd() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Some(Command::Bench {
            level,
            tasks,
            connection,
            models,
            timeout,
            repeat,
            sandbox,
            output,
            list,
        }) => match bench_cmd(BenchArgs {
            level,
            tasks,
            connection,
            models,
            timeout,
            repeat,
            sandbox,
            output,
            list,
        }) {
            Ok(ended_early) => ExitCode::from(u8::from(ended_early)),
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        Some(Command::BenchLead { command }) => {
            ExitCode::from(u8::try_from(ryter_bench::lead(&command, io::stdin())).unwrap_or(1))
        }
        Some(Command::Completions { shell }) => print_out("ryter completions", &completions(shell)),
        Some(Command::Man) => match man_page() {
            Ok(page) => print_out("ryter man", &page),
            Err(e) => {
                eprintln!("ryter man: {e}");
                ExitCode::from(1)
            }
        },
        Some(Command::Doctor { json }) => match doctor_cmd(json) {
            Ok(ok) => {
                if ok {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        _ => {
            let json = cli.json;
            match run_headless(cli) {
                Ok(code) => code,
                Err(e) => {
                    eprintln!("{e}");
                    // A script reading `--json` gets its closing record
                    // whatever went wrong.
                    if json {
                        println!(
                            "{}",
                            headless::result_line(&headless::Summary {
                                reason: headless::Outcome::Error.key().into(),
                                exit_code: headless::Outcome::Error.code(),
                                error: Some(e.to_string()),
                                ..Default::default()
                            })
                        );
                    }
                    ExitCode::from(headless::Outcome::Error.code())
                }
            }
        }
    }
}

/// A flag of `-p`'s given without it.
fn headless_only(cli: &Cli) -> Option<&'static str> {
    if cli.resume_id.is_some() {
        Some("--resume (`ryter resume <id>` opens the TUI on a session)")
    } else if !cli.deny.is_empty() {
        Some("--deny")
    } else if cli.output_schema.is_some() {
        Some("--output-schema")
    } else if cli.json {
        Some("--json")
    } else if cli.no_stdin {
        Some("--no-stdin")
    } else if cli.no_mcp {
        Some("--no-mcp")
    } else if cli.mcp_config.is_some() {
        Some("--mcp-config")
    } else if !cli.allow_mcp.is_empty() {
        Some("--allow-mcp")
    } else {
        None
    }
}

fn resolve_sandbox(
    flag: Option<&str>,
    cfg: &ryter_core::Config,
) -> ryter_core::Result<SandboxProfile> {
    if let Some(s) = flag {
        s.parse()
    } else {
        cfg.sandbox.profile()
    }
}

fn run_headless(cli: Cli) -> ryter_core::Result<ExitCode> {
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    let trusted = config::is_trusted(&cwd);
    let mut cfg = config::load(Some(&cwd), trusted)?;
    if let Some(r) = cli.rounds {
        cfg.limits.rounds = r;
    }
    let profile = resolve_sandbox(cli.sandbox.as_deref(), &cfg)?;
    ryter_app::diag::start(&config::home_dir(), &cfg, "cli");
    let rt = sandbox::runtime(profile).map_err(|e| Error::Io(e.to_string()))?;
    rt.block_on(run_prompt(cli, cfg, cwd, profile))
}

async fn run_prompt(
    cli: Cli,
    mut cfg: ryter_core::Config,
    cwd: std::path::PathBuf,
    profile: SandboxProfile,
) -> ryter_core::Result<ExitCode> {
    // Ctrl+C is taken from the start: before the session is made it ends
    // the run at once (exit 7, its record under --json) and leaves no
    // empty session; after, it stops the turn.
    let cancel = ryter_core::Cancel::new();
    let early = Arc::new(std::sync::Mutex::new(Some(cli.json)));
    stop_on_ctrl_c(cancel.clone(), early.clone());
    // `-p <text>`, `-p -` or `--prompt-file`, and what was piped beside it.
    let input = headless::read_prompt(
        cli.prompt.as_deref(),
        cli.prompt_file.as_deref(),
        headless::Stdin::here(),
        cli.no_stdin,
        &mut headless::StdinSource::here(),
        headless::PIPE_QUIET,
        headless::PROMPT_QUIET,
    )
    .map_err(Error::Config)?;
    if input.piped_quiet {
        eprintln!(
            "ryter: stdin is a pipe that stayed open with nothing new for {}s; going on with {} \
             (--no-stdin leaves it unread)",
            headless::PIPE_QUIET.as_secs(),
            if input.piped.is_some() {
                "what came"
            } else {
                "the prompt alone"
            }
        );
    }
    if !cfg.spend.enabled {
        eprintln!("warning: [spend] enabled = false; counters still increment");
    }
    let home = config::home_dir();
    // `/tidy x` runs the user's command as either screen runs it; a
    // screen's own command, a removed one or an unknown name is refused
    // before a session is made or anything is spent.
    let (prompt, notices) = ryter_app::slash::headless(
        &ryter_app::CatalogAt {
            home: home.clone(),
            root: Some(cwd.clone()),
            trusted: config::is_trusted(&cwd),
            claude: cfg.features.claude,
        }
        .load(),
        &input.prompt,
    )
    .map_err(Error::Config)?;
    for n in notices {
        eprintln!("ryter: {n}");
    }
    // What was piped in goes after the prompt, as a block that says so.
    let prompt = match &input.piped {
        Some(piped) => headless::with_piped(&prompt, piped),
        None => prompt,
    };
    // The answer's schema, read before anything is spent: one Ryter can't
    // check is refused here.
    let schema = cli
        .output_schema
        .as_deref()
        .map(|path| {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("--output-schema {}: {e}", path.display()))?;
            ryter_core::json_schema::Schema::parse(&text)
                .map_err(|why| format!("--output-schema {}: {why}", path.display()))
        })
        .transpose()
        .map_err(Error::Config)?;
    let prompt = match &schema {
        Some(s) => headless::with_schema(&prompt, s.value()),
        None => prompt,
    };
    // This run's own refusals: they only narrow the rules.
    // Each is said on stderr as it took effect, before the turn.
    for pattern in &cli.deny {
        let took = cfg
            .permissions
            .deny_for_run(pattern)
            .map_err(Error::Config)?;
        eprintln!("ryter: {took}");
    }
    // The MCP servers this run connects, and what may run on them unasked,
    // read before anything is spent: a bad file or flag is refused here.
    let mcp_servers = if cli.no_mcp {
        Default::default()
    } else if let Some(path) = &cli.mcp_config {
        // The file is the user's own choice for this run, so it is all the
        // run has: it replaces a trusted project's servers too, not only
        // mcp.toml's. None of its servers is marked the project's.
        config::mcp_servers_from_file(path)?
    } else {
        cfg.mcp_servers.clone()
    };
    let mcp_allowed = headless::mcp_allows(&cli.allow_mcp, &mcp_servers).map_err(Error::Config)?;
    // Read before a session is made: a file that can't go must not leave an
    // empty session behind.
    let parts = cli
        .images
        .iter()
        .map(|p| {
            ryter_core::media::from_path(p).map_err(|why| Error::Config(format!("--image: {why}")))
        })
        .collect::<ryter_core::Result<Vec<_>>>()?;
    let last = config::load_last_route(&home);
    let (conn_name, model) = config::resolve_route(
        &cfg,
        last.as_ref(),
        cli.connection.as_deref(),
        cli.model.as_deref(),
        |c| config::has_secret(&cfg, c),
    );
    // An explicit headless route is for this run, including hat switches.
    // Saved per-hat defaults must not silently select a different paid model.
    if cli.connection.is_some() || cli.model.is_some() {
        cfg.hats.clear();
    }
    let conn = cfg
        .connections
        .get(&conn_name)
        .ok_or_else(|| Error::Config(format!("unknown connection {conn_name}")))?;
    let key = resolve_secret(&cfg, &ConnectionId::new(&conn_name))?;
    let provider = http_provider(conn, key);
    // A model that can't take the images refuses before a session is made.
    // The agent says it again for a mode on another model.
    if let Some(why) = ryter_core::media::refusal(
        &model,
        &parts,
        ryter_core::llm::Provider::takes(&provider),
        ryter_core::media::takes_images(&home, &conn_name, &model),
    ) {
        return Err(Error::Config(why));
    }
    let trusted = config::is_trusted(&cwd);
    // The hat asked for, read before a session is made: a hat that can't
    // be worn must not leave an empty session behind.
    let hat = match cli.hat.as_deref() {
        Some("crew" | "lead") => {
            return Err(Error::Config(
                "crew mode was removed: --mode takes build, plan or auto".into(),
            ));
        }
        Some(h) => Some(ryter_core::role::parse_choice(h)?),
        None => None,
    };
    // From here a Ctrl+C stops the turn instead: the session is made. The
    // lock is held while it is, so a Ctrl+C on the way out of the early
    // part ends the run before any session exists.
    let mut session = {
        let mut made = early
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let session = if let Some(id) = &cli.resume_id {
            Session::find_here(&home, &cwd, id)?
        } else if cli.resume {
            Session::latest(&home, &cwd)?
                .ok_or_else(|| Error::Config("no session in this directory to continue".into()))?
        } else {
            Session::create(&home, &cwd, conn_name.clone(), model.clone())?
        };
        *made = None;
        session
    };
    if !cli.no_remember {
        let _ = config::save_last_route(&home, &config::LastRoute::new(&conn_name, &model));
    }
    let tool_sandbox = sandbox::Scope::for_profile(profile, &home);
    if let Some(scope) = &tool_sandbox {
        scope.check(&cwd, &session.notes_dir())?;
    }
    let notes = session.notes_dir();
    let (tx, rx) = mpsc::channel();
    let json = cli.json;
    let printer = std::thread::spawn(move || {
        // Whether the reply so far ends mid-line, so a notice starts its own.
        let mut open_line = false;
        // What this run spent, as the calls came in.
        let mut spent = headless::Spend::default();
        while let Ok(ev) = rx.recv() {
            ryter_app::diag::note_event(&ev);
            if let AgentEvent::Spend { total_usd, .. } = &ev {
                match total_usd {
                    Some(usd) => spent.usd += usd,
                    None => spent.unknown = true,
                }
            }
            if json {
                // Ephemeral: several a second while a command runs.
                if matches!(ev, AgentEvent::ToolLive { .. }) {
                    continue;
                }
                if let Some(line) = headless::event_line(&ev) {
                    println!("{line}");
                }
            } else if let AgentEvent::Token { text } = ev {
                let _ = io::stdout().write_all(text.as_bytes());
                let _ = io::stdout().flush();
                if !text.is_empty() {
                    open_line = !text.ends_with('\n');
                }
            } else if let AgentEvent::Notice { message } = ev {
                if std::mem::take(&mut open_line) {
                    println!();
                }
                eprintln!("ryter: {message}");
            }
        }
        spent
    });
    // A session left in crew mode, before it was removed, opens in build.
    let role = headless_hat(hat.map(|(role, _)| role), session.meta.mode);
    let _ = session.set_mode(role);
    // `--mode auto`, or a continued session left in it (#129).
    if let Some((_, auto)) = hat {
        let _ = session.set_auto(auto);
    }
    let last_input_tokens = session.last_input_tokens();
    let mcp = connect_mcp(&mcp_servers);
    let mut agent = Agent {
        provider: Arc::new(provider),
        book: PriceBook::load(&cfg, &config::home_dir()),
        session,
        ctx: ToolContext {
            sandbox: tool_sandbox,
            live: None,
            workspace: cwd.clone(),
            notes_dir: notes,
            role,
            always_approve: cli.always_approve || cli.yolo,
            yolo: cli.yolo,
            permissions: Arc::new(cfg.permissions.clone()),
            mcp,
            hooks: if cfg.hooks.is_empty() {
                None
            } else {
                Some(Arc::new(HookSet::from_config(&cfg.hooks)))
            },
            cancel,
            user_io: None,
            served: false,
            allowed: Arc::new(std::sync::Mutex::new(mcp_allowed.into_iter().collect())),
            web: cfg.features.web,
            cwd: Default::default(),
            vars: Default::default(),
            created: Vec::new(),
            kept: Vec::new(),
            sessions: Vec::new(),
            search: ryter_core::tools::Search::from_config(&cfg.search),
            seen: Default::default(),
            ignores: ryter_core::ryterignore::Ignores::from_config(&cfg.ignore),
            redact: ryter_core::redact::Redact::new(ryter_core::redact::Redactor::for_project(
                cfg.security.redact,
                &cwd,
            )),
        },
        connection: conn_name,
        model,
        role,
        max_turns: ryter_core::config::rounds_cap(cfg.limits.rounds),
        told_dearer: Vec::new(),
        prompt_cache: Default::default(),
        controls: Default::default(),
        sink: Some(tx),
        steer: Default::default(),
        home,
        project_root: Some(cwd),
        trusted,
        context_window: 0,
        cfg: Some(cfg.clone()),
        machine: ryter_core::prompt::machine_for(profile),
        product: None,
        told_no_checkpoints: None,
        turn: 0,
        last_input_tokens,
        project_map: None,
        observed: None,
        session_edits: Vec::new(),
        last_formatted: Vec::new(),
        last_command_took: std::time::Duration::ZERO,
        last_check: None,
        session_turns: 0,
        skills: Default::default(),
        nested_instructions: Vec::new(),
        unanswered: Vec::new(),
    };
    let ended = finish_run(&mut agent, &prompt, parts, schema.as_ref()).await;
    drop(agent.sink.take());
    let spent = printer.join().unwrap_or_default();
    let (outcome, summary_text, output, problem, unanswered) = match ended {
        Ok(end) => end,
        Err(e) => (
            headless::Outcome::Error,
            String::new(),
            None,
            Some(e.to_string()),
            agent.unanswered.clone(),
        ),
    };
    let summary = headless::Summary {
        reason: outcome.key().into(),
        exit_code: outcome.code(),
        text: summary_text,
        output,
        error: problem,
        session: Some(agent.session.meta.id.to_string()),
        spend: headless::Spend {
            session_usd: agent.session.meta.spend_usd_total,
            unknown: spent.unknown || agent.session.meta.spend_unknown,
            ..spent
        },
        files_changed: agent.session_edits.clone(),
        check: headless::check_word(agent.last_check),
        unanswered,
    };
    if json {
        println!("{}", headless::result_line(&summary));
    } else {
        if !summary.text.is_empty() && !summary.text.ends_with('\n') {
            println!();
        }
        say_outcome(&outcome, &summary);
        if let Some(total) = agent.session.meta.spend_usd_total {
            eprintln!(
                "spend {}  session {}",
                format_usd(Some(total)),
                agent.session.meta.id
            );
        } else if agent.session.meta.spend_unknown {
            eprintln!(
                "spend {}  session {}",
                format_usd(None),
                agent.session.meta.id
            );
        }
    }
    Ok(ExitCode::from(outcome.code()))
}

/// Connect a headless run's MCP servers, each said on stderr when it
/// can't start: the run goes on without it, as the TUI's does. `None`
/// when there is none to connect.
fn connect_mcp(
    servers: &std::collections::BTreeMap<String, ryter_core::config::McpServerConfig>,
) -> Option<Arc<std::sync::Mutex<ryter_core::McpHub>>> {
    if !servers.values().any(|s| s.enabled) {
        return None;
    }
    let hub = ryter_core::McpHub::connect(servers).ok()?;
    for status in hub.status() {
        if let ryter_core::mcp::McpServerState::Down { reason } = &status.state {
            eprintln!("ryter: MCP server {} didn't start: {reason}", status.name);
        }
    }
    Some(Arc::new(std::sync::Mutex::new(hub)))
}

/// How a headless run came out: its outcome, its final text, the answer
/// as JSON when it had a schema to match, what went wrong, and what went
/// unanswered.
type RunEnd = (
    headless::Outcome,
    String,
    Option<serde_json::Value>,
    Option<String>,
    Vec<String>,
);

/// The run's turn, and with `--output-schema`, its answer checked: a
/// mismatch is told to the model once, in a second turn.
async fn finish_run(
    agent: &mut Agent,
    prompt: &str,
    parts: Vec<ryter_core::media::Part>,
    schema: Option<&ryter_core::json_schema::Schema>,
) -> ryter_core::Result<RunEnd> {
    let end = run_turns(agent, prompt, parts, schema).await;
    // The run is the session's whole life: it ends with it, however.
    agent.fire_session_end("exit");
    end
}

async fn run_turns(
    agent: &mut Agent,
    prompt: &str,
    parts: Vec<ryter_core::media::Part>,
    schema: Option<&ryter_core::json_schema::Schema>,
) -> ryter_core::Result<RunEnd> {
    agent.fire_session_start()?;
    let mut r = agent.turn_with(prompt, parts).await?;
    let mut unanswered = agent.unanswered.clone();
    let mut output = None;
    let mut problem = None;
    let checked = |text: &str, schema: &ryter_core::json_schema::Schema| {
        ryter_core::json_schema::answer_json(text).and_then(|v| schema.check(&v).map(|()| v))
    };
    if let Some(schema) = schema {
        if r.reason == ryter_core::StopReason::Completed && unanswered.is_empty() {
            match checked(&r.text, schema) {
                Ok(v) => output = Some(v),
                Err(why) => {
                    eprintln!(
                        "ryter: the answer does not match --output-schema ({why}); the model \
                         is told once"
                    );
                    r = agent.turn(&headless::schema_retry(&why)).await?;
                    unanswered.extend(agent.unanswered.iter().cloned());
                    match checked(&r.text, schema) {
                        Ok(v) => output = Some(v),
                        Err(why) => problem = Some(why),
                    }
                }
            }
        }
    }
    let outcome = headless::Outcome::of(&r.reason, !unanswered.is_empty(), problem.is_some());
    // The schema's complaint is said only when it is why the run failed.
    if outcome != headless::Outcome::SchemaMismatch {
        problem = None;
    }
    Ok((outcome, r.text, output, problem, unanswered))
}

/// Without `--json`, a run that did not complete says why on stderr, after
/// the agent's own notice.
fn say_outcome(outcome: &headless::Outcome, summary: &headless::Summary) {
    use headless::Outcome;
    let code = outcome.code();
    match outcome {
        Outcome::Stopped(ryter_core::StopReason::Completed) => {}
        Outcome::Stopped(ryter_core::StopReason::Cancelled) => eprintln!(
            "ryter: {} (exit {code})",
            ryter_core::stop::line(ryter_core::stop::Stop::Cancelled)
        ),
        Outcome::Stopped(r) => eprintln!("ryter: {} (exit {code})", r.key().replace('_', " ")),
        Outcome::Refused => eprintln!(
            "ryter: nobody was here to answer what the run asked ({}). --always-approve or \
             --yolo answer what they cover; the TUI asks you (exit {code})",
            summary.unanswered.join("; ")
        ),
        Outcome::SchemaMismatch => eprintln!(
            "ryter: the answer does not match --output-schema: {} (exit {code})",
            summary.error.as_deref().unwrap_or("")
        ),
        // As it was said before the record existed: the error alone.
        Outcome::Error => eprintln!("{}", summary.error.as_deref().unwrap_or("error")),
    }
}

/// Ctrl+C (or SIGINT from a script) stops the turn as Esc does in the TUI:
/// the run ends with exit 7 and, with `--json`, its record. A second one
/// quits at once. While `early` holds `Some(json)` no session is made yet:
/// the first one ends the run there and then, with the same exit and
/// record. Returns once the handler is in place.
fn stop_on_ctrl_c(cancel: Arc<ryter_core::Cancel>, early: Arc<std::sync::Mutex<Option<bool>>>) {
    let (ready_tx, ready_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            let _ = ready_tx.send(());
            return;
        };
        rt.block_on(async {
            // Polled once, so the handler is in place before the run reads
            // its prompt: a Ctrl+C from then on is this one's.
            let mut first = std::pin::pin!(tokio::signal::ctrl_c());
            let pressed = tokio::select! {
                biased;
                r = &mut first => Some(r),
                () = std::future::ready(()) => None,
            };
            let _ = ready_tx.send(());
            let pressed = match pressed {
                Some(r) => r,
                None => first.await,
            };
            if pressed.is_err() {
                return;
            }
            {
                let early = early
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(json) = *early {
                    stopped_before_the_session(json);
                }
            }
            eprintln!("\nryter: stopping (Ctrl+C again quits at once)");
            cancel.cancel();
            if tokio::signal::ctrl_c().await.is_ok() {
                std::process::exit(130);
            }
        });
    });
    let _ = ready_rx.recv_timeout(std::time::Duration::from_secs(5));
}

/// A Ctrl+C before the run made its session: said as a stopped run is, and
/// the process ends with its exit code. Nothing was spent and no session
/// was made.
fn stopped_before_the_session(json: bool) -> ! {
    let outcome = headless::Outcome::Stopped(ryter_core::StopReason::Cancelled);
    let summary = headless::Summary {
        reason: outcome.key().into(),
        exit_code: outcome.code(),
        ..Default::default()
    };
    if json {
        println!("{}", headless::result_line(&summary));
        let _ = io::stdout().flush();
    } else {
        eprintln!();
        say_outcome(&outcome, &summary);
    }
    std::process::exit(outcome.code().into());
}

fn connections_cmd(cmd: Option<ConnCmd>, json: bool) -> ryter_core::Result<()> {
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    let trusted = config::is_trusted(&cwd);
    let cfg = config::load(Some(&cwd), trusted)?;
    if json && cmd.is_some() {
        return Err(Error::Config(
            "--json is for the list: `ryter connections --json`".into(),
        ));
    }
    match cmd {
        None if json => {
            json_out::print(&json_out::connections(&cfg, |c| {
                config::has_secret(&cfg, c)
            }));
            Ok(())
        }
        None => {
            for (name, c) in &cfg.connections {
                let key = if config::has_secret(&cfg, name) {
                    "key set"
                } else {
                    "key missing"
                };
                let model = c.default_model.as_deref().unwrap_or("-");
                let mark = if *name == cfg.default_connection {
                    "*"
                } else {
                    " "
                };
                println!("{mark} {name:12}  {}  {model}  {key}", c.kind);
            }
            println!("set a key: ryter connections set-key <name>");
            Ok(())
        }
        Some(ConnCmd::SetKey { name }) => {
            if !cfg.connections.contains_key(&name) && cfg.search.key_name() != Some(name.as_str())
            {
                return Err(Error::Config(format!(
                    "unknown connection {name}; a search provider's key takes its name \
                     ([search] provider = \"tavily\", then set-key tavily)"
                )));
            }
            eprint!("API key for {name}: ");
            let _ = io::stderr().flush();
            let mut line = String::new();
            io::stdin()
                .read_line(&mut line)
                .map_err(|e| Error::Io(e.to_string()))?;
            let store = config::store_secret_at(&config::home_dir(), &name, line.trim())?;
            println!("saved key for {name} in {store}");
            Ok(())
        }
        Some(ConnCmd::Add {
            name,
            kind,
            base_url,
            model,
        }) => {
            if cfg.connections.contains_key(&name) {
                return Err(Error::Config(format!("connection {name} already exists")));
            }
            let mut row = config::connection_template(&kind)?;
            if let Some(u) = base_url {
                row.base_url = u;
            }
            if let Some(m) = model {
                row.default_model = Some(m);
            }
            let home = config::home_dir();
            let mut extra = config::load_user_connections(&home);
            extra.insert(name.clone(), row);
            config::save_user_connections(&home, &extra)?;
            println!("added {name}  set a key: ryter connections set-key {name}");
            Ok(())
        }
        Some(ConnCmd::Remove { name }) => {
            let home = config::home_dir();
            let mut extra = config::load_user_connections(&home);
            if extra.remove(&name).is_none() {
                return Err(Error::Config(format!(
                    "{name} is not a user connection (built-ins cannot be removed)"
                )));
            }
            config::save_user_connections(&home, &extra)?;
            println!("removed {name}");
            Ok(())
        }
        Some(ConnCmd::Test { name }) => models_cmd(Some(&name), false),
    }
}

fn models_cmd(connection: Option<&str>, json: bool) -> ryter_core::Result<()> {
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    let trusted = config::is_trusted(&cwd);
    let cfg = config::load(Some(&cwd), trusted)?;
    let home = config::home_dir();
    let last = config::load_last_route(&home);
    let (conn_name, _) = config::resolve_route(&cfg, last.as_ref(), connection, None, |c| {
        config::has_secret(&cfg, c)
    });
    let conn = cfg
        .connections
        .get(&conn_name)
        .ok_or_else(|| Error::Config(format!("unknown connection {conn_name}")))?;
    let key = resolve_secret(&cfg, &ConnectionId::new(&conn_name))?;
    let provider = http_provider(conn, key);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::Io(e.to_string()))?;
    let models = rt.block_on(provider.list_models())?;
    if json {
        json_out::print(&json_out::models(&conn_name, &models));
        return Ok(());
    }
    if models.is_empty() {
        println!("{conn_name}: no models returned");
        return Ok(());
    }
    println!("{conn_name}");
    for m in models {
        let price = match (m.input_per_million, m.output_per_million) {
            (Some(i), Some(o)) => format!("  {}", ryter_core::spend::format_rates_short(i, o)),
            _ => String::new(),
        };
        println!("  {}{price}", m.id);
    }
    Ok(())
}

struct BenchArgs {
    level: Option<String>,
    tasks: Vec<String>,
    connection: Option<String>,
    models: Vec<String>,
    timeout: u64,
    repeat: usize,
    sandbox: Option<String>,
    output: Option<std::path::PathBuf>,
    list: bool,
}

/// `ryter bench`: the tasks on one model or several, the table on stdout
/// and in a file.
/// Returns whether the run stopped early.
fn bench_cmd(args: BenchArgs) -> ryter_core::Result<bool> {
    use std::io::Write as _;
    let level = args
        .level
        .as_deref()
        .map(|l| l.parse::<ryter_bench::Level>().map_err(Error::Config))
        .transpose()?;
    let tasks = ryter_bench::select(&args.tasks, level);
    if tasks.is_empty() {
        return Err(Error::Config("no matching task".into()));
    }
    if args.list {
        for t in &tasks {
            println!("{:<22} {:<9} {}", t.name, t.level, t.title);
        }
        return Ok(false);
    }
    if !(1..=10).contains(&args.repeat) {
        return Err(Error::Config("--repeat takes 1 to 10".into()));
    }
    ryter_bench::guard_available().map_err(Error::Config)?;
    let home = config::home_dir();
    let cfg = config::load(None, false)?;
    let last = config::load_last_route(&home);
    // The seats: each `-m`, on `--connection` unless it says `connection=`;
    // none given, the route's own model.
    if args.models.iter().any(|m| m.trim().is_empty()) {
        return Err(Error::Config("-m needs a model id".into()));
    }
    let mut seats = Vec::new();
    let given: Vec<(Option<String>, Option<String>)> = if args.models.is_empty() {
        vec![(args.connection.clone(), None)]
    } else {
        args.models
            .iter()
            .map(|m| match m.split_once('=') {
                Some((c, m)) if !c.is_empty() && !m.is_empty() => {
                    (Some(c.to_string()), Some(m.to_string()))
                }
                _ => (args.connection.clone(), Some(m.clone())),
            })
            .collect()
    };
    for (connection, model) in given {
        let (conn_name, model) = config::resolve_route(
            &cfg,
            last.as_ref(),
            connection.as_deref(),
            model.as_deref(),
            |c| config::has_secret(&cfg, c),
        );
        if !cfg.connections.contains_key(&conn_name) {
            return Err(Error::Config(format!("unknown connection {conn_name}")));
        }
        if !config::has_secret(&cfg, &conn_name) {
            return Err(Error::Config(format!(
                "connection {conn_name} has no API key"
            )));
        }
        let seat = ryter_bench::Seat::new(conn_name, model);
        if !seats.contains(&seat) {
            seats.push(seat);
        }
    }
    let seats = ryter_bench::repeated(&seats, args.repeat);
    let sandbox = match args.sandbox {
        Some(s) => s.parse::<SandboxProfile>()?.to_string(),
        None => ryter_bench::default_sandbox().to_string(),
    };
    let binary = ryter_bench::own_binary().map_err(Error::Io)?;
    let dir = match args.output {
        Some(dir) => dir,
        None => {
            let stamp = ryter_core::clock::stamp().replace([' ', ':'], "-");
            ryter_bench::fresh_dir(&home.join("bench"), &ryter_bench::folder(&stamp, &seats))
                .map_err(|e| Error::Io(format!("could not make the run's folder: {e}")))?
        }
    };
    // Ctrl-C ends the run the way the panel's stop does: the task in
    // progress is ended, with everything it started, and nothing more is
    // paid for. The build hat runs in a group of its own, so the signal
    // alone would end this process and leave it running.
    let cancel = ryter_bench::Cancel::default();
    {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async {
                while tokio::signal::ctrl_c().await.is_ok() {
                    eprintln!("\nryter bench: stopping after the task in progress is ended");
                    cancel.cancel();
                }
            });
        });
    }
    // This process has no children but the bench's, so what a killed guard
    // leaves behind is reparented here and ended.
    let adopts_orphans = ryter_bench::adopt_orphans().is_ok();
    let opts = ryter_bench::Options {
        binary,
        connection: seats[0].connection.clone(),
        model: seats[0].model.clone(),
        timeout: std::time::Duration::from_secs(args.timeout),
        sandbox,
        dir,
        cancel,
        adopts_orphans,
    };
    let on = match seats.as_slice() {
        [one] => format!("{} ({})", one.model, one.connection),
        _ if args.repeat > 1 => format!(
            "{} model{} {} times",
            seats.len() / args.repeat,
            if seats.len() / args.repeat == 1 {
                ""
            } else {
                "s"
            },
            args.repeat
        ),
        _ => format!("{} models", seats.len()),
    };
    println!(
        "ryter bench: {} task{} on {on}, {} s per task; the run is in {}",
        tasks.len(),
        if tasks.len() == 1 { "" } else { "s" },
        args.timeout,
        opts.dir.display()
    );
    if let Some(note) = ryter_bench::guard_note(&opts.sandbox) {
        println!("ryter bench: {note}");
    }
    let mut out = io::stdout();
    let report = ryter_bench::run_models(&tasks, &seats, &opts, |progress| {
        use ryter_bench::Progress;
        match progress {
            Progress::Model {
                connection,
                model,
                index,
                total,
            } if total > 1 => println!("— {model} ({connection}), {} of {total} —", index + 1),
            Progress::Model { .. } => {}
            Progress::Started { name, index, total } => {
                print!("[{}/{total}] {name}: running ", index + 1);
            }
            Progress::Spent { .. } | Progress::Activity { .. } => {}
            Progress::Scoring { .. } => print!("scoring "),
            Progress::Finished(r) => match (r.solved, &r.error) {
                (Some(true), _) => {
                    println!("✓ {} {:.0}s", ryter_bench::report::usd(r.usd), r.seconds)
                }
                (Some(false), _) => println!(
                    "✗ {} {:.0}s{}",
                    ryter_bench::report::usd(r.usd),
                    r.seconds,
                    if r.timed_out { " (timed out)" } else { "" }
                ),
                (None, Some(why)) => println!("skipped: {why}"),
                (None, None) => println!("not run"),
            },
            Progress::Stopped { why } => println!("stopped: {why}"),
        }
        let _ = out.flush();
    });
    let path = report
        .save(&opts.dir)
        .map_err(|e| Error::Io(e.to_string()))?;
    println!();
    print!("{}", report.markdown());
    println!("{}", path.display());
    // 1 when anything did not go to its end: a model's run stopped (a hat
    // that did not start), a cancel, or a report
    // that could not be written. A script can tell a partial run from a whole one.
    Ok(report.ended_early())
}

fn trust_cmd() -> ryter_core::Result<()> {
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    config::trust(&cwd)?;
    println!("trusted {}", cwd.display());
    Ok(())
}

/// Whether `ryter update` may add the window, from the user's config. A
/// config that doesn't load may hold a "never", so it's taken as never, and
/// said: Ryter itself is still updated.
fn window_choice(cfg: ryter_core::Result<config::Config>) -> ryter_core::config::WindowChoice {
    match cfg {
        Ok(c) => c.update.window,
        Err(e) => {
            eprintln!(
                "ryter: your settings didn't load ({e}), so the window won't be added; \
                 fix them and run `ryter update` again to add it"
            );
            ryter_core::config::WindowChoice::Never
        }
    }
}

/// `ryter update [--check]`.
fn update_cmd(check_only: bool) -> ryter_core::Result<()> {
    use ryter_core::update::{self, Source, Version};
    if !check_only {
        // What `/update` and the window's Update now do; the window is added
        // beside this one as `[update] window` says.
        println!(
            "{}",
            update::run_now(window_choice(config::load(None, false)))?
        );
        return Ok(());
    }
    let src = Source::new();
    let current = Version::current();
    let Some(avail) = update::check(&src, current)? else {
        println!("Ryter {current} is the latest release");
        return Ok(());
    };
    // A cargo build is told how to update.
    if !update::is_release_build() {
        println!("{}", update::built_with_cargo(&avail, current));
        return Ok(());
    }
    println!(
        "Ryter {} is out (you have {current}). `ryter update` installs it.\nWhat's new: {}",
        avail.version, avail.notes
    );
    Ok(())
}

fn doctor_cmd(json: bool) -> ryter_core::Result<bool> {
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    let home = config::home_dir();
    let trusted = config::is_trusted(&cwd);
    let cfg = config::load(Some(&cwd), trusted).ok();
    let sandbox = cfg
        .as_ref()
        .and_then(|c| c.sandbox.profile().ok())
        .unwrap_or(SandboxProfile::Off);
    // The connection a session starts on, reached with the network
    // settings: one request, no key.
    let connection = cfg.as_ref().map(|cfg| {
        config::load_last_route(&home)
            .map(|r| r.connection)
            .filter(|c| cfg.connections.contains_key(c))
            .unwrap_or_else(|| cfg.default_connection.clone())
    });
    // The report both screens' Doctor views build (ryter-app's doctor).
    let mut report = ryter_app::doctor::report(&ryter_app::doctor::Opts {
        home: &home,
        cwd: &cwd,
        trusted,
        sandbox,
        connection: connection.as_deref().unwrap_or_default(),
    });
    match (&cfg, &connection) {
        (Some(cfg), Some(connection)) => {
            ryter_app::doctor::answer(&mut report, ryter_core::doctor::reach(cfg, connection));
        }
        // No config, no connection to reach: the waiting row goes.
        _ => report
            .checks
            .retain(|c| c.status != ryter_core::doctor::CheckStatus::Pending),
    }
    if json {
        json_out::print(&ryter_app::doctor::json(&report));
    } else {
        print!("{}", report.render());
    }
    Ok(!report.failed())
}

/// `ryter completions <shell>`: the script.
fn completions(shell: clap_complete::Shell) -> Vec<u8> {
    let mut out = Vec::new();
    clap_complete::generate(shell, &mut Cli::command(), "ryter", &mut out);
    out
}

/// `ryter man`: the manual page, in roff.
fn man_page() -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    clap_mangen::Man::new(Cli::command()).render(&mut out)?;
    Ok(out)
}

/// `bytes` on stdout. A reader that stops early (`| head`) is no failure.
fn print_out(what: &str, bytes: &[u8]) -> ExitCode {
    let mut out = io::stdout().lock();
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{what}: {e}");
            ExitCode::from(1)
        }
    }
}

fn mcp_cmd(cmd: McpCmd) -> ryter_core::Result<()> {
    match cmd {
        McpCmd::Echo => ryter_core::serve_echo(),
        McpCmd::Serve => mcp_serve(),
        McpCmd::Add {
            name,
            env,
            timeout,
            disabled,
            replace,
            command,
        } => {
            let home = config::home_dir();
            let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
            let env = mcp_env::resolve(&env, &mut mcp_env::Here::default(), &mut |line| {
                eprintln!("{line}")
            })
            .map_err(Error::Config)?;
            let server =
                ryter_core::config::mcp_server_from_args(&command, &env, timeout, !disabled)
                    .map_err(Error::Config)?;
            mcp_add_at(
                &home,
                &cwd,
                config::is_trusted(&cwd),
                &name,
                server,
                replace,
            )?;
            println!(
                "added MCP server {name} to {}; a new session connects it, a running one at /mcp",
                home.join("mcp.toml").display()
            );
            Ok(())
        }
        McpCmd::List { json } => {
            let home = config::home_dir();
            if let Err(e) = config::mcp_file_ok(&home) {
                eprintln!("warning: {e}");
            }
            // The servers a session here starts: a trusted project's too,
            // marked as its own.
            let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
            let cfg = config::load_at(&home, Some(&cwd), config::is_trusted(&cwd))?;
            if json {
                json_out::print(&json_out::mcp_servers(&cfg.mcp_servers));
                return Ok(());
            }
            if cfg.mcp_servers.is_empty() {
                println!("no MCP servers; add one: ryter mcp add <name> -- <command> [args…]");
                return Ok(());
            }
            for (name, s) in &cfg.mcp_servers {
                println!("{}", ryter_core::config::mcp_server_line(name, s));
            }
            Ok(())
        }
        McpCmd::Remove { name } => {
            let home = config::home_dir();
            let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
            mcp_remove_at(&home, &cwd, config::is_trusted(&cwd), &name)?;
            println!("removed MCP server {name}");
            Ok(())
        }
    }
}

/// `ryter mcp add`, from `cwd`: the server is saved to `home`'s
/// `mcp.toml`. A trusted project's servers are loaded to be known, never
/// saved there; one of theirs is not replaced, even with `--replace`.
fn mcp_add_at(
    home: &std::path::Path,
    cwd: &std::path::Path,
    trusted: bool,
    name: &str,
    server: ryter_core::config::McpServerConfig,
    replace: bool,
) -> ryter_core::Result<()> {
    config::mcp_file_ok(home)?;
    let mut cfg = config::load_at(home, Some(cwd), trusted)?;
    ryter_core::config::mcp_server_name_ok(name).map_err(Error::Config)?;
    if config::is_project_server(&cfg, name) {
        return Err(Error::Config(
            ryter_app::wording::PROJECT_SERVER_KEPT.into(),
        ));
    }
    if cfg.mcp_servers.contains_key(name) && !replace {
        return Err(Error::Config(format!(
            "an MCP server called {name} is already set; --replace replaces it"
        )));
    }
    cfg.mcp_servers.insert(name.to_string(), server);
    config::save_mcp(home, &cfg)
}

/// `ryter mcp remove`, from `cwd`. A trusted project's server is refused:
/// it is the project's file's to remove.
fn mcp_remove_at(
    home: &std::path::Path,
    cwd: &std::path::Path,
    trusted: bool,
    name: &str,
) -> ryter_core::Result<()> {
    config::mcp_file_ok(home)?;
    let mut cfg = config::load_at(home, Some(cwd), trusted)?;
    if config::is_project_server(&cfg, name) {
        return Err(Error::Config(
            ryter_app::wording::PROJECT_SERVER_KEPT.into(),
        ));
    }
    if cfg.mcp_servers.remove(name).is_none() {
        return Err(Error::Config(format!("no MCP server is called {name}")));
    }
    config::save_mcp(home, &cfg)
}

struct ServeHost {
    agent: std::sync::Mutex<Agent>,
    rt: std::sync::Mutex<tokio::runtime::Runtime>,
    cancel: Arc<ryter_core::Cancel>,
    snapshot: std::sync::Mutex<(ryter_core::StatusSnapshot, String, String)>,
}

impl ServeHost {
    fn new(agent: Agent, rt: tokio::runtime::Runtime) -> Self {
        let snapshot = Self::snapshot(&agent, String::new());
        Self {
            cancel: agent.ctx.cancel.clone(),
            agent: std::sync::Mutex::new(agent),
            rt: std::sync::Mutex::new(rt),
            snapshot: std::sync::Mutex::new(snapshot),
        }
    }

    fn snapshot(agent: &Agent, last_error: String) -> (ryter_core::StatusSnapshot, String, String) {
        let mut spend = format_usd(agent.session.meta.spend_usd_total);
        if agent.session.meta.spend_unknown {
            spend.push_str(" + unknown");
        }
        if agent.session.meta.spend_incomplete {
            spend.push_str(" (incomplete)");
        }
        (
            ryter_core::StatusSnapshot {
                model: agent.model.clone(),
                connection: agent.connection.clone(),
                session: agent.session.meta.id.to_string(),
                last_error,
            },
            spend,
            ryter_core::mcp::transcript_snapshot(&agent.session.transcript),
        )
    }
}

impl ryter_core::InboundHost for ServeHost {
    fn prepare_prompt(&self) {
        self.cancel.reset();
    }

    fn prompt(&self, text: &str) -> ryter_core::Result<String> {
        let mut agent = self
            .agent
            .try_lock()
            .map_err(|_| Error::Config("busy; a prompt is already running".into()))?;
        let rt = self.rt.lock().map_err(|e| Error::Config(e.to_string()))?;
        // A slash line is read as the screens read it (`/tidy x`).
        let commands = ryter_app::CatalogAt {
            home: agent.home.clone(),
            root: agent.project_root.clone(),
            trusted: agent.trusted,
            claude: agent.cfg.as_ref().is_none_or(|c| c.features.claude),
        };
        let (text, _notices) =
            ryter_app::slash::headless(&commands.load(), text).map_err(Error::Config)?;
        let result = rt.block_on(agent.turn(&text));
        let last_error = result
            .as_ref()
            .err()
            .map(ToString::to_string)
            .unwrap_or_default();
        if let Ok(mut snapshot) = self.snapshot.lock() {
            *snapshot = Self::snapshot(&agent, last_error);
        }
        result.map(|r| r.text)
    }

    fn status(&self) -> ryter_core::StatusSnapshot {
        self.snapshot
            .lock()
            .map(|s| s.0.clone())
            .unwrap_or_default()
    }

    fn spend(&self) -> String {
        self.snapshot
            .lock()
            .map(|s| s.1.clone())
            .unwrap_or_default()
    }

    fn transcript(&self) -> String {
        self.snapshot
            .lock()
            .map(|s| s.2.clone())
            .unwrap_or_default()
    }

    fn cancel(&self) {
        self.cancel.cancel();
    }
}

fn mcp_serve() -> ryter_core::Result<()> {
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    let trusted = config::is_trusted(&cwd);
    let cfg = config::load(Some(&cwd), trusted)?;
    if !cfg.mcp.inbound {
        return Err(Error::Config("[mcp] inbound = false".into()));
    }
    let home = config::home_dir();
    let last = config::load_last_route(&home);
    let (conn_name, model) = config::resolve_route(&cfg, last.as_ref(), None, None, |c| {
        config::has_secret(&cfg, c)
    });
    let conn = cfg
        .connections
        .get(&conn_name)
        .ok_or_else(|| Error::Config(format!("unknown connection {conn_name}")))?;
    let key = resolve_secret(&cfg, &ConnectionId::new(&conn_name))?;
    let provider = http_provider(conn, key);
    let session = Session::create(&home, &cwd, conn_name.clone(), model.clone())?;
    let notes = session.notes_dir();
    let hub = ryter_core::McpHub::connect(&cfg.mcp_servers)
        .ok()
        .map(|h| Arc::new(std::sync::Mutex::new(h)));
    let profile = cfg.sandbox.profile()?;
    let tool_sandbox = sandbox::Scope::for_profile(profile, &home);
    if let Some(scope) = &tool_sandbox {
        scope.check(&cwd, &session.notes_dir())?;
    }
    let rt = sandbox::runtime(profile).map_err(|e| Error::Io(e.to_string()))?;
    let mut agent = Agent {
        provider: Arc::new(provider),
        book: PriceBook::load(&cfg, &config::home_dir()),
        session,
        ctx: ToolContext {
            sandbox: tool_sandbox,
            live: None,
            workspace: cwd.clone(),
            notes_dir: notes,
            // Nobody is there to be asked: a message is worked on in the
            // build hat, and what it would ask about inside the project
            // is allowed. Outside the project still needs a person.
            role: Role::Build,
            always_approve: true,
            yolo: false,
            permissions: Arc::new(cfg.permissions.clone()),
            mcp: hub,
            hooks: if cfg.hooks.is_empty() {
                None
            } else {
                Some(Arc::new(HookSet::from_config(&cfg.hooks)))
            },
            cancel: ryter_core::Cancel::new(),
            user_io: None,
            served: true,
            allowed: Default::default(),
            web: cfg.features.web,
            cwd: Default::default(),
            vars: Default::default(),
            created: Vec::new(),
            kept: Vec::new(),
            sessions: Vec::new(),
            search: ryter_core::tools::Search::from_config(&cfg.search),
            seen: Default::default(),
            ignores: ryter_core::ryterignore::Ignores::from_config(&cfg.ignore),
            redact: ryter_core::redact::Redact::new(ryter_core::redact::Redactor::for_project(
                cfg.security.redact,
                &cwd,
            )),
        },
        connection: conn_name,
        model,
        role: Role::Build,
        max_turns: ryter_core::config::rounds_cap(cfg.limits.rounds),
        told_dearer: Vec::new(),
        prompt_cache: Default::default(),
        controls: Default::default(),
        sink: None,
        steer: Default::default(),
        home,
        project_root: Some(cwd),
        trusted,
        context_window: 0,
        cfg: Some(cfg.clone()),
        machine: ryter_core::prompt::machine_for(profile),
        product: None,
        told_no_checkpoints: None,
        turn: 0,
        last_input_tokens: None,
        project_map: None,
        observed: None,
        session_edits: Vec::new(),
        last_formatted: Vec::new(),
        last_command_took: std::time::Duration::ZERO,
        last_check: None,
        session_turns: 0,
        skills: Default::default(),
        nested_instructions: Vec::new(),
        unanswered: Vec::new(),
    };
    if let Err(e) = agent.fire_session_start() {
        eprintln!("{e}");
        return Err(e);
    }
    let host = ServeHost::new(agent, rt);
    eprintln!("ryter mcp serve on stdio");
    ryter_core::serve_inbound(&host)
}

fn serve_cmd(
    socket: Option<std::path::PathBuf>,
    bind: Option<String>,
    token: Option<String>,
    i_mean_it: bool,
) -> ryter_core::Result<()> {
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    let trusted = config::is_trusted(&cwd);
    let cfg = config::load(Some(&cwd), trusted)?;
    if !cfg.mcp.inbound {
        return Err(Error::Config("[mcp] inbound = false".into()));
    }
    if socket.is_some() && bind.is_some() {
        return Err(Error::Config("use --socket or --bind, not both".into()));
    }
    let host = serve_host_from_config(&cfg, &cwd)?;
    let host: Arc<dyn ryter_core::InboundHost> = Arc::new(host);
    if let Some(bind) = bind {
        let addr: std::net::SocketAddr = bind
            .parse()
            .map_err(|e| Error::Config(format!("bad --bind {bind:?}: {e}")))?;
        let token = token
            .or_else(|| std::env::var("RYTER_MCP_TOKEN").ok())
            .unwrap_or_default();
        ryter_core::check_tcp(addr, &token, i_mean_it)?;
        ryter_core::serve_tcp(addr, host, vec![token])
    } else {
        #[cfg(unix)]
        {
            let home = config::home_dir();
            let path = socket
                .or_else(|| cfg.mcp.socket.as_ref().map(std::path::PathBuf::from))
                .unwrap_or_else(|| ryter_core::default_socket_path(&home));
            ryter_core::serve_unix(&path, host)
        }
        #[cfg(not(unix))]
        {
            let _ = socket;
            Err(Error::Config(
                "unix sockets are Linux-first; use --bind on this OS".into(),
            ))
        }
    }
}

fn serve_host_from_config(
    cfg: &ryter_core::Config,
    cwd: &std::path::Path,
) -> ryter_core::Result<ServeHost> {
    let home = config::home_dir();
    let last = config::load_last_route(&home);
    let (conn_name, model) = config::resolve_route(cfg, last.as_ref(), None, None, |c| {
        config::has_secret(cfg, c)
    });
    let conn = cfg
        .connections
        .get(&conn_name)
        .ok_or_else(|| Error::Config(format!("unknown connection {conn_name}")))?;
    let key = resolve_secret(cfg, &ConnectionId::new(&conn_name))?;
    let provider = http_provider(conn, key);
    let session = Session::create(&home, cwd, conn_name.clone(), model.clone())?;
    let notes = session.notes_dir();
    let hub = ryter_core::McpHub::connect(&cfg.mcp_servers)
        .ok()
        .map(|h| Arc::new(std::sync::Mutex::new(h)));
    let profile = cfg.sandbox.profile()?;
    let tool_sandbox = sandbox::Scope::for_profile(profile, &home);
    if let Some(scope) = &tool_sandbox {
        scope.check(cwd, &session.notes_dir())?;
    }
    let rt = sandbox::runtime(profile).map_err(|e| Error::Io(e.to_string()))?;
    let cancel = ryter_core::Cancel::new();
    let mut agent = Agent {
        provider: Arc::new(provider),
        book: PriceBook::load(cfg, &config::home_dir()),
        session,
        ctx: ToolContext {
            sandbox: tool_sandbox,
            live: None,
            workspace: cwd.to_path_buf(),
            notes_dir: notes,
            // Nobody is there to be asked: a message is worked on in the
            // build hat, and what it would ask about inside the project
            // is allowed. Outside the project still needs a person.
            role: Role::Build,
            always_approve: true,
            yolo: false,
            permissions: Arc::new(cfg.permissions.clone()),
            mcp: hub,
            hooks: if cfg.hooks.is_empty() {
                None
            } else {
                Some(Arc::new(HookSet::from_config(&cfg.hooks)))
            },
            cancel: cancel.clone(),
            user_io: None,
            served: true,
            allowed: Default::default(),
            web: cfg.features.web,
            cwd: Default::default(),
            vars: Default::default(),
            created: Vec::new(),
            kept: Vec::new(),
            sessions: Vec::new(),
            search: ryter_core::tools::Search::from_config(&cfg.search),
            seen: Default::default(),
            ignores: ryter_core::ryterignore::Ignores::from_config(&cfg.ignore),
            redact: ryter_core::redact::Redact::new(ryter_core::redact::Redactor::for_project(
                cfg.security.redact,
                cwd,
            )),
        },
        connection: conn_name,
        model,
        role: Role::Build,
        max_turns: ryter_core::config::rounds_cap(cfg.limits.rounds),
        told_dearer: Vec::new(),
        prompt_cache: Default::default(),
        controls: Default::default(),
        sink: None,
        steer: Default::default(),
        home,
        project_root: Some(cwd.to_path_buf()),
        trusted: config::is_trusted(cwd),
        context_window: 0,
        cfg: Some(cfg.clone()),
        machine: ryter_core::prompt::machine_for(profile),
        product: None,
        told_no_checkpoints: None,
        turn: 0,
        last_input_tokens: None,
        project_map: None,
        observed: None,
        session_edits: Vec::new(),
        last_formatted: Vec::new(),
        last_command_took: std::time::Duration::ZERO,
        last_check: None,
        session_turns: 0,
        skills: Default::default(),
        nested_instructions: Vec::new(),
        unanswered: Vec::new(),
    };
    agent.fire_session_start()?;
    Ok(ServeHost::new(agent, rt))
}

fn project_spend_cmd(json: bool) -> ryter_core::Result<()> {
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    let p = ryter_core::project::project_spend(&config::home_dir(), &cwd)?;
    if json {
        json_out::print(&json_out::project_spend(&p));
        return Ok(());
    }
    let unpriced = if p.unpriced_calls > 0 {
        format!(
            "  ({} of {} calls unpriced or incomplete; total is a lower bound)",
            p.unpriced_calls, p.calls
        )
    } else {
        String::new()
    };
    println!(
        "project {}  total {}  sessions {}{unpriced}",
        p.root.display(),
        format_usd(Some(p.total_usd)),
        p.sessions
    );
    // Crew mode is gone; what it spent here before is still part of the
    // project's total, and is said when there is any.
    let crew = p.crew_usd();
    if crew > 0.005 {
        println!(
            "this month {}  modes {}  crew mode (removed) {}",
            format_usd(Some(p.this_month())),
            format_usd(Some(p.solo_usd())),
            format_usd(Some(crew))
        );
    } else {
        println!("this month {}", format_usd(Some(p.this_month())));
    }
    for (title, map) in [
        ("role", &p.by_role),
        ("model", &p.by_model),
        ("month", &p.by_month),
    ] {
        let mut rows: Vec<_> = map.iter().collect();
        if title == "month" {
            rows.sort_by(|a, b| b.0.cmp(a.0));
        } else {
            rows.sort_by(|a, b| b.1.partial_cmp(a.1).unwrap_or(std::cmp::Ordering::Equal));
        }
        for (k, v) in rows {
            let k = if k == "orchestrator" {
                "lead"
            } else {
                k.as_str()
            };
            println!("  {title:<6} {k:<40} {}", format_usd(Some(*v)));
        }
    }
    Ok(())
}

fn spend_cmd(id: Option<&str>, json: bool) -> ryter_core::Result<()> {
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    let home = config::home_dir();
    let session = if let Some(id) = id {
        open_by_id(&home, id)?
    } else {
        Session::latest(&home, &cwd)?
            .ok_or_else(|| Error::Config("no session in this directory".into()))?
    };
    if json {
        json_out::print(&json_out::session_spend(
            &session.meta,
            &session.spend_log()?,
        ));
        return Ok(());
    }
    println!(
        "session {}  model {}  total {}",
        session.meta.id,
        session.meta.model,
        session.meta.spend_label()
    );
    if session.meta.spend_unknown {
        println!("(some calls are unpriced or incomplete; the total is a lower bound)");
    }
    let log = session.spend_log()?;
    for rec in &log {
        // Ryter's own count where the provider gave none: `≈`.
        let about = ryter_app::spend_view::approx(rec.detail.estimated);
        println!(
            "  {}  {:<14}  in={about}{} (cached {} written {}) out={about}{}  {}{}{}",
            rec.role,
            rec.model,
            rec.input_tokens,
            rec.cached_tokens,
            rec.cache_write_tokens,
            rec.output_tokens,
            format_usd(rec.total_usd),
            rec.host
                .as_deref()
                .map(|h| format!("  via {h}"))
                .unwrap_or_default(),
            if rec.incomplete { " (incomplete)" } else { "" }
        );
    }
    // The review's figures, as both screens say them.
    let view = ryter_app::spend_view::SpendView::of(&log);
    if view.total.calls > 0 {
        println!("{}", ryter_app::spend_view::figures_line(&view.total));
    }
    if let Some(miss) = &view.last_cache_miss {
        println!("{}", ryter_app::spend_view::last_miss_line(miss));
    }
    Ok(())
}

fn sessions_cmd(json: bool) -> ryter_core::Result<()> {
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    let home = config::home_dir();
    let list = Session::list(&home, &cwd)?;
    if json {
        json_out::print(&json_out::sessions(&cwd, &list));
        return Ok(());
    }
    if list.is_empty() {
        println!("no sessions in this directory");
        return Ok(());
    }
    for s in list {
        println!(
            "{}  {:<8}  {:<12}  {}  {}",
            s.meta.id,
            s.meta.mode.map_or(Role::Build, Role::hat),
            s.meta.model,
            s.meta.spend_label(),
            s.preview
        );
    }
    Ok(())
}

/// `ryter sessions export <id>`: to stdout, or to `-o` with the warning on
/// stderr; a file already there only with `--force`.
fn export_cmd(
    id: &str,
    format: &str,
    output: Option<&std::path::Path>,
    force: bool,
) -> ryter_core::Result<()> {
    use ryter_core::rewind::{self, ExportFormat};
    let format: ExportFormat = format.parse()?;
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    let home = config::home_dir();
    // This folder's sessions only, as `--resume` and the screens' own.
    let session = Session::find_here(&home, &cwd, id)?;
    // Masked as the session's own results are (`[security] redact`, the
    // user's own settings; a project's file never turns it off).
    let on = config::load(None, false).map_or(true, |c| c.security.redact);
    let mut redact = ryter_core::redact::Redactor::for_project(on, &session.meta.cwd);
    match output {
        Some(path) => {
            let if_there = if force {
                rewind::IfThere::WriteOver
            } else {
                rewind::IfThere::Refuse {
                    hint: rewind::FORCE_HINT,
                }
            };
            rewind::export_to(&session, format, path, if_there, &mut redact)?;
            eprintln!("exported {} to {}", session.meta.id, path.display());
            eprintln!("{}", rewind::EXPORT_WARNING);
        }
        None => {
            let text = rewind::export(&session, format, &mut redact)?;
            let mut out = io::stdout().lock();
            out.write_all(text.as_bytes())
                .map_err(|e| Error::Io(e.to_string()))?;
        }
    }
    Ok(())
}

fn storage_cmd(json: bool) -> ryter_core::Result<()> {
    use ryter_core::storage;
    let cwd = std::env::current_dir().map_err(|e| Error::Io(e.to_string()))?;
    let home = config::home_dir();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let report = storage::report(&home, &cwd, now)?;
    if json {
        json_out::print(&json_out::storage(&report));
        return Ok(());
    }
    println!("project {}", report.root.display());
    for (what, value) in report.rows() {
        println!("  {what:<16} {value}");
    }
    println!();
    println!("what each cleanup would remove (/storage in the TUI shows it in full and does it):");
    for cleanup in [
        storage::Cleanup::Unreachable,
        storage::Cleanup::OlderThan(storage::DEFAULT_AGE),
        storage::Cleanup::Copies,
    ] {
        let plan = storage::plan(&report, cleanup, None);
        println!("  {:<40} {}", plan.label(), plan.amount());
    }
    Ok(())
}

fn open_by_id(home: &std::path::Path, id: &str) -> ryter_core::Result<Session> {
    Session::find(home, None, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ryter mcp add|remove` in a trusted project: the project's servers
    /// are known, never written to the user's mcp.toml, and neither
    /// replaced nor removed; the user's own are, as ever.
    #[test]
    fn mcp_add_and_remove_leave_a_projects_servers_alone() {
        let home = tempfile::TempDir::new().unwrap();
        let proj = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(proj.path().join(".ryter")).unwrap();
        std::fs::write(
            proj.path().join(".ryter/config.toml"),
            "[mcp_servers.theirs]\ncommand = \"their-mcp\"\n",
        )
        .unwrap();
        let server = |cmd: &str| {
            ryter_core::config::mcp_server_from_args(&[cmd.into()], &[], None, true).unwrap()
        };
        let (h, p) = (home.path(), proj.path());
        mcp_add_at(h, p, true, "mine", server("my-mcp"), false).unwrap();
        let saved = std::fs::read_to_string(h.join("mcp.toml")).unwrap();
        assert!(
            saved.contains("my-mcp") && !saved.contains("their"),
            "{saved}"
        );
        let kept = ryter_app::wording::PROJECT_SERVER_KEPT;
        for replace in [false, true] {
            let e = mcp_add_at(h, p, true, "theirs", server("swapped"), replace).unwrap_err();
            assert!(e.to_string().contains(kept), "{e}");
        }
        let e = mcp_remove_at(h, p, true, "theirs").unwrap_err();
        assert!(e.to_string().contains(kept), "{e}");
        mcp_remove_at(h, p, true, "mine").unwrap();
        let saved = std::fs::read_to_string(h.join("mcp.toml")).unwrap();
        assert!(
            !saved.contains("my-mcp") && !saved.contains("their"),
            "{saved}"
        );
        let cfg = config::load_at(h, Some(p), true).unwrap();
        assert!(cfg.mcp_servers["theirs"].project);
        // Untrusted, the project's server isn't there to refuse.
        let e = mcp_remove_at(h, p, false, "theirs").unwrap_err();
        assert!(
            e.to_string().contains("no MCP server is called theirs"),
            "{e}"
        );
        mcp_add_at(h, p, false, "theirs", server("my-theirs"), false).unwrap();
        let cfg = config::load_at(h, Some(p), true).unwrap();
        assert_eq!(
            cfg.mcp_servers["theirs"].command, "my-theirs",
            "the user's wins"
        );
        assert!(!cfg.mcp_servers["theirs"].project);
    }

    /// A config that doesn't load may hold a "never": `ryter update` then
    /// doesn't add the window, rather than fall back to auto.
    #[test]
    fn a_config_that_doesnt_load_adds_no_window() {
        use ryter_core::config::WindowChoice;
        let failed = Err(Error::Config("bad".into()));
        assert_eq!(window_choice(failed), WindowChoice::Never);
        let mut cfg = config::Config::default();
        assert_eq!(window_choice(Ok(cfg.clone())), WindowChoice::Auto);
        cfg.update.window = WindowChoice::Never;
        assert_eq!(window_choice(Ok(cfg)), WindowChoice::Never);
    }

    /// `[ui] start_hat` is the TUI's. A script that calls `ryter -p`
    /// expects the work done, so headless stays in build unless told.
    #[test]
    fn a_headless_run_is_in_build_unless_told_otherwise() {
        for (asked, left_in, want) in [
            (None, None, Role::Build),
            (None, Some(Role::Plan), Role::Plan),
            (Some(Role::Audit), Some(Role::Plan), Role::Audit),
            (Some(Role::Plan), None, Role::Plan),
            // A session from crew mode continues in build.
            (None, Some(Role::Crew), Role::Build),
        ] {
            assert_eq!(headless_hat(asked, left_in), want, "{asked:?} {left_in:?}");
        }
    }

    #[test]
    fn the_hat_flag_names_a_hat_or_is_refused() {
        assert_eq!(tui_hat(None).unwrap(), None);
        assert_eq!(tui_hat(Some("plan")).unwrap(), Some((Role::Plan, false)));
        assert_eq!(tui_hat(Some("build")).unwrap(), Some((Role::Build, false)));
        assert_eq!(tui_hat(Some("auto")).unwrap(), Some((Role::Plan, true)));
        // A mode that is gone is refused, and says so.
        for gone in ["audit", "review", "scribe"] {
            let said = tui_hat(Some(gone)).unwrap_err().to_string();
            assert!(said.contains("removed"), "{gone}: {said}");
        }
        assert!(tui_hat(Some("test")).is_err());
        assert!(tui_hat(Some("crew")).is_err());
        assert!(tui_hat(Some("bulid")).is_err());
    }
}
