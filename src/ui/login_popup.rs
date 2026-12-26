//! The popup of a harness's login (`login.rs`): which provider, for pi, and
//! then the harness's own login in the same terminal.

use crate::app::ctx::Ctx;
use crate::app::fallback;
use crate::app::login::Login;
use crate::domain::harness::Harness;
use anyhow::{Context, Result};
use std::io::{BufRead, Write};

/// `switch`: a yes to go on on this harness waits for the login.
pub fn run(ctx: &Ctx, harness: Harness, provider: Option<String>, switch: bool) -> Result<()> {
    let done = login(ctx, harness, provider);
    if switch {
        fallback::logged_in(&ctx.store, matches!(done, Ok(true)))?;
    }
    let why = match done {
        Ok(true) => return Ok(()),
        Ok(false) => format!("{harness} still has no login."),
        Err(e) => format!("{e:#}"),
    };
    // The popup closes with this process.
    ask(&format!("\n{why} Press enter to close.")).map(drop)
}

/// Whether there is a login at the end.
fn login(ctx: &Ctx, harness: Harness, provider: Option<String>) -> Result<bool> {
    let mut login = Login::at(ctx, harness, provider)?;
    let dir = &ctx.store.root;
    if harness == Harness::Pi && login.provider.is_none() {
        let all = login.providers(dir)?;
        println!("pi logs in to one of these providers:\n");
        for (i, p) in all.iter().enumerate() {
            println!("{:>4}  {p}", i + 1);
        }
        println!();
        let mut says = "Which one? Its number or name, or nothing to leave: ";
        login.provider = loop {
            let line = ask(says)?;
            if line.is_empty() {
                return Ok(false);
            }
            if let Some(p) = chosen(&all, &line) {
                break Some(p.clone());
            }
            says = "Not one of them. Its number or name, or nothing to leave: ";
        };
    }
    println!("The login of {harness} itself:\n");
    let mut c = login.command();
    c.current_dir(dir)
        .status()
        .with_context(|| format!("running {harness}"))?;
    login.ready(dir)
}

fn chosen<'a>(all: &'a [String], line: &str) -> Option<&'a String> {
    match line.parse::<usize>() {
        Ok(i) => all.get(i.checked_sub(1)?),
        Err(_) => all.iter().find(|p| p.eq_ignore_ascii_case(line)),
    }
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
