//! The popup of a harness's login or logout (`login.rs`): which provider, for
//! pi, and then the harness's own command in the same terminal.

use crate::app::ctx::Ctx;
use crate::app::fallback;
use crate::app::home_pane::{self, Report};
use crate::app::login::{Login, wanted};
use crate::domain::harness::Harness;
use anyhow::{Context, Result};
use std::io::{BufRead, Write};
use std::process::Stdio;

/// `switch`: a yes to go on on this harness waits for the login. `out`: its
/// logout instead.
pub fn run(ctx: &Ctx, login: Login, switch: bool, out: bool) -> Result<()> {
    let harness = login.harness;
    let done = act(ctx, login, out);
    if switch {
        fallback::logged_in(&ctx.store, matches!(done, Ok(Some(true))))?;
    }
    let why = match done {
        // Left before the harness was asked.
        Ok(None) if !switch => return Ok(()),
        Ok(Some(ready)) if ready != out => {
            let what = if out { "logged out" } else { "logged in" };
            if !switch {
                home_pane::report(ctx, &Report::Note(format!("{harness}: {what}")))?;
            }
            return Ok(());
        }
        // Its logout leaves what is not in its own file.
        Ok(_) if out => format!("{harness} still has a login, from the environment or its configuration."),
        Ok(_) => format!("{harness} still has no login."),
        Err(e) => format!("{e:#}"),
    };
    // The popup closes with this process.
    ask(&format!("\n{why} Press enter to close.")).map(drop)
}

/// Whether there is a login at the end; none when the user left the list of
/// providers.
fn act(ctx: &Ctx, mut login: Login, out: bool) -> Result<Option<bool>> {
    let (harness, dir) = (login.harness, &ctx.store.root);
    if harness == Harness::Pi && login.provider.is_none() {
        let all = login.providers(dir)?;
        let what = if out { "logs out of" } else { "logs in to" };
        println!("pi {what} one of these providers:\n");
        for (i, p) in all.iter().enumerate() {
            println!("{:>4}  {p}", i + 1);
        }
        println!();
        if !out {
            println!("With --api-key after it, pi saves a key instead of signing in with an account.\n");
        }
        let mut says = "Which one? Its number or name, or nothing to leave: ";
        login.provider = loop {
            let line = ask(says)?;
            if line.is_empty() {
                return Ok(None);
            }
            let (name, key) = wanted(&line);
            if let Some(p) = name.and_then(|n| chosen(&all, n)) {
                login.api_key |= key;
                break Some(p.clone());
            }
            says = "Not one of them. Its number or name, or nothing to leave: ";
        };
    }
    println!("The {} of {harness} itself:\n", if out { "logout" } else { "login" });
    let mut c = login.command(out);
    c.current_dir(dir);
    let running = || format!("running {harness}");
    if harness == Harness::Codex && login.api_key && !out {
        // It takes the key from a pipe only.
        let key = secret("The API key, which is not shown, or nothing to leave: ")?;
        if key.is_empty() {
            return Ok(None);
        }
        let mut child = c.stdin(Stdio::piped()).spawn().with_context(running)?;
        // One that ended at once says why itself.
        let _ = writeln!(child.stdin.take().context("stdin")?, "{key}");
        child.wait()?;
    } else {
        c.status().with_context(running)?;
    }
    login.ready(dir).map(Some)
}

fn chosen<'a>(all: &'a [String], line: &str) -> Option<&'a String> {
    match line.parse::<usize>() {
        Ok(i) => all.get(i.checked_sub(1)?),
        Err(_) => all.iter().find(|p| p.eq_ignore_ascii_case(line)),
    }
}

/// A line the terminal does not show.
fn secret(says: &str) -> Result<String> {
    // SAFETY: a zeroed termios is a valid one to be filled, and both calls
    // only read or write it.
    let old = unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        (libc::tcgetattr(libc::STDIN_FILENO, &mut t) == 0).then_some(t)
    };
    let set = |t: &libc::termios| unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, t) };
    if let Some(mut t) = old {
        t.c_lflag &= !libc::ECHO;
        set(&t);
    }
    let line = ask(says);
    if let Some(t) = old {
        set(&t);
    }
    println!();
    line
}

fn ask(says: &str) -> Result<String> {
    print!("{says}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_is_chosen_by_number_or_name() {
        let all = ["openai".to_string(), "xai".into()];
        let of = |line| chosen(&all, line).map(String::as_str);
        assert_eq!(
            (of("2"), of("XAI"), of("1")),
            (Some("xai"), Some("xai"), Some("openai"))
        );
        assert_eq!((of("0"), of("3"), of("x")), (None, None, None));
    }
}
