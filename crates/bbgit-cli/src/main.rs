//! `bbgit`: command-line client for the bbgit core library.

mod cli;
mod commands;
mod complete;
mod eventfmt;
mod matches;
mod render;
mod session;
mod shell;
mod teams;

use std::io::IsTerminal;
use std::process::ExitCode;

use anyhow::Result;
use clap::Parser;

use cli::{Cli, ColorChoice, Command};
use render::Out;
use session::Session;

/// Output cut off by the reader (`bbgit … | head`): stop quietly, as a Unix tool killed by
/// SIGPIPE would (status 128 + 13), instead of panicking. `println!` panics on a closed pipe,
/// and restoring the default SIGPIPE handler would take unsafe code.
fn quiet_on_broken_pipe() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| info.payload().downcast_ref::<&str>().copied())
            .unwrap_or("");
        if payload.contains("Broken pipe") || payload.contains("os error 32") {
            std::process::exit(141);
        }
        default(info);
    }));
}

fn main() -> ExitCode {
    quiet_on_broken_pipe();
    let cli = Cli::parse();
    let out = Out {
        color: use_color(cli.color),
    };
    match run(cli, out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", out.error(&format!("{e:#}")));
            ExitCode::FAILURE
        }
    }
}

fn use_color(choice: ColorChoice) -> bool {
    match choice {
        ColorChoice::Always => true,
        ColorChoice::Never => false,
        ColorChoice::Auto => {
            std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
        }
    }
}

fn run(cli: Cli, out: Out) -> Result<()> {
    if let Some(Command::Init {
        rulesets,
        admin,
        admin_name,
    }) = &cli.command
    {
        return commands::init(&cli.db, out, rulesets, admin, admin_name.as_deref());
    }
    let mut session = Session::open(&cli.db, out)?;
    match cli.command {
        Some(Command::Open { slug }) => {
            session.focus(None, cli.as_user.as_deref(), None)?;
            shell::run(session, Some(&slug))
        }
        None => {
            if cli.league.is_none() {
                let _ = <Cli as clap::CommandFactory>::command().print_help();
                return Ok(());
            }
            session.focus(
                cli.league.as_deref(),
                cli.as_user.as_deref(),
                cli.role.as_deref(),
            )?;
            shell::run(session, None)
        }
        Some(command) => {
            session.focus(
                cli.league.as_deref(),
                cli.as_user.as_deref(),
                cli.role.as_deref(),
            )?;
            commands::execute(&mut session, command)
        }
    }
}
