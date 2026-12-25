//! Tests may run inside a chat that n8s drives, in a tmux pane, under an
//! agent: none of that may reach them or the processes they start. The
//! variables a test needs, it sets itself.

const INHERITED: [&str; 3] = ["N8S_", "TMUX", "CLAUDE"];

/// Runs before `main`, so before the test harness starts any thread.
#[ctor::ctor(unsafe)]
fn forget_the_surrounding_chat() {
    let names: Vec<_> = std::env::vars_os().map(|(name, _)| name).collect();
    for name in names {
        if INHERITED
            .iter()
            .any(|prefix| name.to_string_lossy().starts_with(prefix))
        {
            // SAFETY: no other thread exists yet to read the environment.
            unsafe { std::env::remove_var(&name) };
        }
    }
}
