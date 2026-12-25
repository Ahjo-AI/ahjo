//! `ahjo`: the node, and the CLI over its commands.

mod config_migrate;

use std::ffi::OsString;
use std::path::PathBuf;

use ahjo::{AREAS, TOOL_SETS, install};
use ahjo_core::Error;
use ahjo_core::commands::VersionsListed;
use ahjo_core::versions::build_name;
use ahjo_node_kit::identity::Identity;
use ahjo_node_kit::{NodeClient, NodeError, Options, Unreachable, cli, config, hook, listing, mcp};
use anyhow::Result;

const USAGE: &str = "ahjo: the node of Ahjo Swarm, and the command line over its commands.

usage:
  ahjo <noun> <verb> [args] [--json] [--node id|url]   a command of the node, e.g. ahjo session list
  ahjo <noun> [--node id|url]                          a noun's verbs and their arguments
  ahjo help [noun|--all] [--node id|url]               the nouns; a noun's verbs; every command
  ahjo version [list] [--json] [--node addr:port]      this build, and the node that answers;
                                                       list: each version and what moved
  ahjo serve [--config file] [--listen addr:port]      run the node here, in the foreground
  ahjo install [--app file] [--root dir] ...           this build as a systemd user unit
  ahjo install desk|brain [NAME] ...                   an instance of Ahjo Desk or Ahjo Brain here
  ahjo upgrade [swarm|desk|brain] ...                  replace everything installed here; sessions stay
  ahjo uninstall [--unit name]                         take the unit and its build away
  ahjo uninstall desk|brain [NAME]                     take one instance's unit away
  ahjo installed [--json]                              what is installed here, and its health
  ahjo connect swarm|desk|brain [NAME] on|off          its connections to the apps installed here
  ahjo host run [--memory GiB] ... -- command          run a command once this machine has room for it
  ahjo host change [--hold GiB] [--card GiB] [--wait]  more or less room for the job this runs in
  ahjo mcp [--area name]... [--node addr:port]         the node's commands as MCP tools on stdio
  ahjo kinds                                           who owns which frame kinds
  ahjo hook <url> [--then command...] [payload]        (run by a program's own hook)
  ahjo --version                                       this build's version

ahjo <command> --help says more. A <required> argument may also be given as --name value;
after -- every word is a value, as is the word after a flag that takes one (--text=--json too).
Without --node a command goes to this machine's node, or, where ahjo was installed from a node
(install.json beside it, as on Windows), to that node.
With --json the answer is JSON on stdout, and an error is {\"error\":{\"code\",\"message\"}} on stderr.
Exit codes: 0 done, 1 the command failed, 2 the command line was wrong, 3 no node answers.";

const SERVE_USAGE: &str = "usage: ahjo serve [--config file] [--listen addr:port]";
const MCP_USAGE: &str = "usage: ahjo mcp [--area name]... [--node addr:port]";
const VERSION_USAGE: &str = "usage: ahjo version [list] [--json] [--node addr:port]";
const HELP_USAGE: &str = "usage: ahjo help [noun|--all] [--node id|url]";

/// What `ahjo <command> --help` says for the binary's own commands.
fn own_help(command: &str) -> Option<String> {
    Some(match command {
        "serve" => format!(
            "{SERVE_USAGE}
Run the node in the foreground until Ctrl-C or SIGTERM. Terminal sessions
belong to tmux and live on when it stops. ahjo install runs the same thing
as a systemd user unit.

  --config  file: the config to read (default {})
  --listen  addr:port: where to listen (default [node] listen in the config,
            or else this environment's port on 127.0.0.1)",
            Identity::config_dir()
                .map(|dir| dir.join(config::FILE).display().to_string())
                .unwrap_or_else(|_| "~/.config/ahjo/config.toml".into())
        ),
        "mcp" => format!(
            "{MCP_USAGE}
Serve the node's commands as MCP tools over stdin and stdout, for an agent
harness that starts its servers as programs. The tools are the commands
ahjo help lists, named <noun>_<verb>. Each area is a server of its own, so
a harness that needs only some pays only for their tools; without --area
it serves every one. Over HTTP the same are /mcp/<area>[,<area>...] and /mcp.

  --area  one of {} (node: the node's own commands); again for more
  --node  addr:port: the node to relay to (default: this machine's)",
            servers().join(", ")
        ),
        "version" => format!(
            "{VERSION_USAGE}
Print this build's version and the version of the node that answers: Ahjo 13,
each deploy to the user's machine counting one. Exits 3 when no node answers,
and 1 when one answers with an error. ahjo --version prints only this build's.

  list    every version the node's build reaches, newest first, with its
          notes on what moved (the node's version_list)
  --json  the same as JSON: version (the build, 0.0.1+commit), number, and
          node (id, address, version, number) or null
  --node  addr:port: the node to ask (default: this machine's)"
        ),
        "help" => format!(
            "{HELP_USAGE}
List the node's nouns, each with its verbs; with a noun, its verbs and their
arguments; with --all, every command with what it does.

  --all   every command, one line each

  --node  id|url: the node whose commands to list (default: this machine's)"
        ),
        "kinds" => "usage: ahjo kinds
Print which area owns which frame kinds on the socket between the node and
the app. For someone changing Ahjo."
            .into(),
        hook::VERB => "usage: ahjo hook <url> [--then command...] [payload]
Post a payload (the last argument, or stdin) to a path on this machine's
node. Run by a harness's own hook, which ahjo sets up; it always exits 0 so
a hook never stalls the program that ran it. After --then comes another
command to run with the same payload."
            .into(),
        "install" => format!(
            "{}\n\n{}\n{}",
            install::INSTALL_HELP,
            install::PRODUCT_INSTALL_USAGE,
            install::PRODUCT_INSTALL_HELP
        ),
        "upgrade" => install::UPGRADE_HELP.into(),
        "uninstall" => format!(
            "{}\n\n{}\n{}",
            install::UNINSTALL_HELP,
            install::PRODUCT_UNINSTALL_USAGE,
            install::PRODUCT_UNINSTALL_HELP
        ),
        "installed" => install::INSTALLED_HELP.into(),
        "connect" => install::CONNECT_HELP.into(),
        _ => return None,
    })
}

/// Whether a noun's arguments name no verb, and at most the node to ask.
fn is_for_help(args: &[String]) -> bool {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--node" => drop(args.next()),
            "--help" | "-h" => {}
            flag if flag.starts_with("--node=") => {}
            _ => return false,
        }
    }
    true
}

fn usage(why: impl std::fmt::Display, usage: &str) -> anyhow::Error {
    cli::Usage(format!("{why}\n{usage}")).into()
}

/// Whether `flag` stands among the flags of `args`, before any `--`.
fn flagged(args: &[String], flag: &[&str]) -> bool {
    args.iter()
        .take_while(|a| *a != "--")
        .any(|a| flag.contains(&a.as_str()))
}

fn asks_help(args: &[String]) -> bool {
    flagged(args, &["--help", "-h"])
}

fn main() {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let Some(code) = host_verb(&args) {
        std::process::exit(code);
    }
    let words: Result<Vec<String>, OsString> =
        args.into_iter().map(OsString::into_string).collect();
    let words = words.unwrap_or_else(|word| {
        eprintln!("ahjo: {} is not UTF-8", word.display());
        std::process::exit(2);
    });
    let mut words = words.into_iter();
    let command = words.next().unwrap_or_default();
    let args: Vec<String> = words.collect();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("start the runtime");
    runtime.block_on(async {
        let json = flagged(&args, &["--json"]);
        let code = match run(&command, &args).await {
            Ok(code) => code,
            Err(error) => failed(&error, json),
        };
        std::process::exit(code);
    })
}

/// Runs one of the binary's own verbs below `host` and answers its exit
/// code, or takes no part. It comes before the runtime, whose threads a job's
/// signals must not reach, and a job's arguments need not be UTF-8.
#[cfg(target_os = "linux")]
fn host_verb(args: &[OsString]) -> Option<i32> {
    if args.first()? != "host" {
        return None;
    }
    let verb = args.get(1)?.clone();
    ahjo_host::admission::command::run(&verb, args.get(2..)?.to_vec())
}

#[cfg(not(target_os = "linux"))]
fn host_verb(args: &[OsString]) -> Option<i32> {
    let verb = format!("{} {}", args.first()?.to_str()?, args.get(1)?.to_str()?);
    ahjo::HOST_VERBS.contains(&verb.as_str()).then(|| {
        let why = format!("ahjo {verb} is for Linux, where jobs run in systemd scopes");
        failed(&Error::new("not_here", why).into(), false)
    })
}

/// `ahjo host` and its help: the binary's own verbs, which need no node, and
/// then the node's.
async fn host_help(args: &[String]) -> Result<i32> {
    println!(
        "This machine's own verbs, for Linux, which need no node (--help says more):
  ahjo host run      wait until there is room for a command, and run it
  ahjo host change   more or less room for the job this runs in
  ahjo host room     which jobs have room, and which wait for it
  ahjo host reserve  keep the graphics card, or some of it, for the user
  ahjo host create   make the ledger of a new state folder
  ahjo host close    end that: the folder gives out no room any more
  ahjo host repair   make a broken ledger again, with the jobs that run"
    );
    println!("\nThe node's:");
    match cli::run("host", args, &mut std::io::stdout()).await {
        // Help is still help with no node running.
        Err(error) if error.is::<Unreachable>() && !flagged(args, &["--node"]) => {
            println!("  listed here while it runs: {error:#}");
            Ok(0)
        }
        told => told,
    }
}

/// Says why a command did not run, on stderr, and answers its exit code: 3
/// when no node answers, 2 when the command line was wrong, else 1.
fn failed(error: &anyhow::Error, json: bool) -> i32 {
    let (shaped, exit) = if let Some(unreachable) = error.downcast_ref::<Unreachable>() {
        let message = match ahjo_node_kit::address::installed() {
            Some(node) if node == unreachable.authority => format!(
                "{unreachable}. This ahjo was installed from that node: is it running, and does \
                 this machine reach it (Tailscale)? --node names another node"
            ),
            _ => format!(
                "{unreachable}. Start it with ahjo serve, or with systemctl --user start ahjo \
                 where ahjo install put it; --node names another node"
            ),
        };
        (Error::new("no_node", message), 3)
    } else if let Some(wrong) = error.downcast_ref::<cli::Usage>() {
        (Error::new("bad_arguments", wrong.to_string()), 2)
    } else if let Some(known) = error.downcast_ref::<Error>() {
        (known.clone(), 1)
    } else if let Some(refused) = error.downcast_ref::<NodeError>() {
        (Error::new(refused.code.clone(), format!("{error:#}")), 1)
    } else {
        (Error::new("failed", format!("{error:#}")), 1)
    };
    match json {
        true => eprintln!("{}", serde_json::json!({ "error": shaped })),
        // The message is whole without its code, which is for programs.
        false if matches!(shaped.code.as_str(), "bad_arguments" | "no_node" | "failed") => {
            eprintln!("ahjo: {}", shaped.message)
        }
        false => eprintln!("ahjo: {shaped}"),
    }
    exit
}

async fn run(command: &str, args: &[String]) -> Result<i32> {
    if command == hook::VERB && !asks_help(args) {
        hook::report(args);
        return Ok(0);
    }
    if asks_help(args)
        && let Some(help) = own_help(command)
    {
        println!("{help}");
        return Ok(0);
    }
    match command {
        "" | "-h" | "--help" | "help" => help(args).await,
        "serve" => serve(args).await.map(|()| 0),
        "connect" if cfg!(windows) => Err(Error::new(
            "not_here",
            "ahjo connect acts on the servers ahjo install set up, which Windows has none of",
        )
        .into()),
        "install" | "upgrade" | "uninstall" | "installed" if cfg!(windows) => Err(Error::new(
            "not_here",
            format!(
                "ahjo {command} puts a node in place as a systemd unit, which Windows has not. \
                 Ahjo on Windows comes from a node: Update in any Ahjo app brings every program, \
                 this one too, to the node's build, and the line that installed it repairs it"
            ),
        )
        .into()),
        "install" | "upgrade" | "uninstall" | "installed" | "connect" => {
            Ok(install::run(command, args).await)
        }
        "--version" | "-V" => {
            println!("ahjo {}", ahjo_node_kit::VERSION);
            Ok(0)
        }
        "version" => version(args).await,
        "kinds" => {
            print!("{}", listing::kinds_table(AREAS));
            Ok(0)
        }
        "mcp" => {
            let (node, areas) = mcp_arguments(args)?;
            let node = node.unwrap_or_else(ahjo_node_kit::address::local);
            mcp::stdio(&node, &areas).await.map(|()| 0)
        }
        flag if flag.starts_with('-') => Err(usage(
            format!("unknown flag {flag}"),
            "ahjo --help lists the commands",
        )),
        "host" if is_for_help(args) => host_help(args).await,
        noun => {
            cli::run_with_files(
                noun,
                args,
                &mut std::io::stdout(),
                ahjo_relays::DOCUMENT_FILE_ARGUMENTS,
            )
            .await
        }
    }
}

/// Every MCP server a node can have: one per area, the node's own, and
/// each tool set.
fn servers() -> Vec<&'static str> {
    AREAS
        .iter()
        .map(|area| area.name)
        .chain([mcp::NODE])
        .chain(TOOL_SETS.iter().map(|set| set.name))
        .collect()
}

/// The node and the areas of `ahjo mcp`.
fn mcp_arguments(args: &[String]) -> Result<(Option<String>, Vec<String>)> {
    let (mut node, mut areas) = (None, Vec::new());
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| {
            args.next()
                .filter(|v| !v.is_empty())
                .cloned()
                .ok_or_else(|| usage(format!("{flag} needs a value"), MCP_USAGE))
        };
        match arg.as_str() {
            "--node" => node = Some(value("--node")?),
            "--area" => {
                let area = value("--area")?;
                if !servers().contains(&area.as_str()) {
                    return Err(usage(
                        format!("no area {area}; the areas are {}", servers().join(", ")),
                        MCP_USAGE,
                    ));
                }
                areas.push(area);
            }
            other => return Err(usage(format!("unexpected {other}"), MCP_USAGE)),
        }
    }
    Ok((node, areas))
}

/// `ahjo help`: the usage and the node's commands, or one noun's verbs.
async fn help(args: &[String]) -> Result<i32> {
    let (noun, all, node) = help_arguments(args)?;
    if let Some(noun) = noun {
        if let Some(own) = own_help(noun) {
            println!("{own}");
            return Ok(0);
        }
        let node: Vec<String> = node
            .map(|node| vec!["--node".to_owned(), node.to_owned()])
            .unwrap_or_default();
        if noun == "host" {
            return host_help(&node).await;
        }
        return cli::run(noun, &node, &mut std::io::stdout()).await;
    }
    println!("{USAGE}");
    let commands = match all {
        true => cli::overview(node).await.map(|commands| {
            format!("\nEvery command of the running node (ahjo <noun> <verb> --help):\n{commands}")
        }),
        false => cli::index(node).await.map(|nouns| {
            format!(
                "\nThe running node's nouns and their verbs. ahjo <noun> says what each verb \
                 does;\nahjo help --all lists every command.\n{nouns}"
            )
        }),
    };
    match commands {
        Ok(commands) => println!("{commands}"),
        // Help is still help with no node of one's own running.
        Err(error) if node.is_none() && error.is::<Unreachable>() => println!(
            "\nThe node's commands are listed here while it runs: {error:#}.\n\
             Start it with ahjo serve, or put it in place with ahjo install."
        ),
        Err(error) => return Err(error),
    }
    Ok(0)
}

/// The optional noun, `--all` and node of `ahjo help`.
fn help_arguments(args: &[String]) -> Result<(Option<&str>, bool, Option<&str>)> {
    let (mut noun, mut all, mut node) = (None, false, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--all" && noun.is_none() {
            all = true;
        } else if arg == "--node" {
            node = Some(
                args.next()
                    .filter(|node| !node.is_empty())
                    .ok_or_else(|| usage("--node needs a node id or URL", HELP_USAGE))?
                    .as_str(),
            );
        } else if let Some(given) = arg.strip_prefix("--node=").filter(|v| !v.is_empty()) {
            node = Some(given);
        } else if arg.starts_with('-') || noun.is_some() || all {
            return Err(usage(format!("unexpected {arg}"), HELP_USAGE));
        } else {
            noun = Some(arg.as_str());
        }
    }
    Ok((noun, all, node))
}

/// This build's version, and the version of the node that answers.
async fn version(args: &[String]) -> Result<i32> {
    let mut node = None;
    let mut json = false;
    let mut list = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => json = true,
            "list" => list = true,
            "--node" => {
                node = Some(
                    args.next()
                        .ok_or_else(|| usage("--node needs addr:port", VERSION_USAGE))?
                        .clone(),
                )
            }
            other => return Err(usage(format!("unexpected {other}"), VERSION_USAGE)),
        }
    }
    let node = node.unwrap_or_else(ahjo_node_kit::address::local);
    let url = match node.contains("://") {
        true => node.clone(),
        false => format!("http://{node}"),
    };
    let client = NodeClient::new(Some(&format!("{}/", url.trim_end_matches('/'))))
        .map_err(|error| usage(format!("--node {node}: {error:#}"), VERSION_USAGE))?;
    if list {
        return version_list(&client, &node, json).await;
    }
    let health = client
        .request(axum::http::Method::GET, "/api/health", None, None)
        .await;
    // The node's number, from its own list; a node older than the list
    // has none.
    let theirs = match &health {
        Ok((health, _)) => {
            let build = health["version"].as_str().unwrap_or_default().to_owned();
            let listed = client
                .request(axum::http::Method::GET, "/api/versions", None, None)
                .await
                .ok()
                .and_then(|(v, _)| serde_json::from_value::<VersionsListed>(v).ok());
            Some((build, listed.and_then(|l| l.current)))
        }
        Err(_) => None,
    };
    let own = ahjo_core::versions::of(&ahjo_node_kit::versions(), ahjo_node_kit::VERSION)
        .map(|v| v.number);
    if json {
        let answering = health.as_ref().ok().map(|(health, _)| {
            serde_json::json!({
                "id": health["node"], "address": node, "version": health["version"],
                "number": theirs.as_ref().and_then(|t| t.1),
            })
        });
        let answer = serde_json::json!({
            "version": ahjo_node_kit::VERSION, "number": own, "node": answering,
        });
        println!("{}", serde_json::to_string_pretty(&answer)?);
        // No node answering is exit 3; a node that answered with an error
        // is a failure like any other command's, exit 1 with its error.
        return Ok(match health {
            Ok(_) => 0,
            Err(error) if error.is::<Unreachable>() => 3,
            Err(error) => failed(&error, true),
        });
    }
    println!("ahjo is {}", build_name(own, ahjo_node_kit::VERSION));
    match health {
        Ok((health, _)) => {
            let (build, number) = theirs.unwrap_or_default();
            println!(
                "node {} on {node} runs {}",
                health["node"].as_str().unwrap_or("?"),
                build_name(number, &build)
            );
            Ok(0)
        }
        Err(error) if error.is::<Unreachable>() => {
            println!("{error:#}");
            Ok(3)
        }
        Err(error) => {
            println!("the node on {node} did not say: {error:#}");
            Ok(1)
        }
    }
}

/// `ahjo version list`: the node's versions and their notes.
async fn version_list(client: &NodeClient, node: &str, json: bool) -> Result<i32> {
    let listed = match client
        .request(axum::http::Method::GET, "/api/versions", None, None)
        .await
    {
        Ok((listed, _)) => listed,
        Err(error) if error.is::<Unreachable>() => {
            println!("{error:#}");
            return Ok(3);
        }
        Err(error) => return Ok(failed(&error, json)),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&listed)?);
        return Ok(0);
    }
    let listed: VersionsListed = serde_json::from_value(listed)
        .map_err(|e| anyhow::anyhow!("the node on {node} sent versions that do not read: {e}"))?;
    if listed.versions.is_empty() {
        println!(
            "the node on {node} runs {}, and no version is deployed before it",
            build_name(None, &listed.build)
        );
        return Ok(0);
    }
    for v in &listed.versions {
        let running = if listed.current == Some(v.number) {
            " (the node runs this)"
        } else {
            ""
        };
        println!("{} · {}{running}", v.name(), v.date);
        for line in v.notes.lines().filter(|l| !l.trim().is_empty()) {
            println!("  {}", line.trim());
        }
    }
    Ok(0)
}

/// Serves until Ctrl-C or SIGTERM.
async fn serve(args: &[String]) -> Result<()> {
    let dir = Identity::config_dir()?;
    let mut file = dir.join(config::FILE);
    let mut listen = None;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| usage(format!("{flag} needs a value"), SERVE_USAGE))
        };
        match flag.as_str() {
            "--config" => file = PathBuf::from(value()?),
            "--listen" => listen = Some(value()?.clone()),
            _ => return Err(usage(format!("unknown flag {flag}"), SERVE_USAGE)),
        }
    }
    let (config, rename) = config_migrate::ConfigRename::load(&file)?;
    let running = ahjo_node_kit::serve::start_with_config_commit(
        Options {
            dir,
            config,
            listen,
            home: None,
            liveness: Default::default(),
        },
        AREAS,
        TOOL_SETS,
        || rename.map_or(Ok(()), config_migrate::ConfigRename::save),
    )
    .await?;
    ahjo_node_kit::serve::stopped().await;
    running.stop().await
}
