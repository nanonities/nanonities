//! A key that comes together with a resize is read at once, not with the key
//! after it. crossterm's default event source loses it: that is why
//! `Cargo.toml` asks for `use-dev-tty`.
//!
//! One test in this file: it replaces the stdin and stdout of its process.

use nanonities::ui::QUEUED;
use ratatui::crossterm::event::{self, Event, KeyCode};
use ratatui::crossterm::terminal;
use std::ptr::null_mut;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(1);

fn next(wait: Duration) -> Option<Event> {
    event::poll(wait).unwrap().then(|| event::read().unwrap())
}

fn is_key(e: &Option<Event>, c: char) -> bool {
    matches!(e, Some(Event::Key(k)) if k.code == KeyCode::Char(c))
}

#[test]
fn a_key_that_comes_with_a_resize_is_read() {
    let (mut master, mut slave) = (0, 0);
    let mut size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: plain calls on descriptors this test owns.
    let stdout = unsafe {
        assert_eq!(
            libc::openpty(&mut master, &mut slave, null_mut(), null_mut(), &raw mut size),
            0
        );
        let stdout = libc::dup(1);
        assert!(libc::dup2(slave, 0) == 0 && libc::dup2(slave, 1) == 1);
        stdout
    };
    let press = |keys: &[u8]| {
        // SAFETY: as above.
        assert_eq!(
            unsafe { libc::write(master, keys.as_ptr().cast(), keys.len()) },
            keys.len() as isize
        );
        // The kernel brings them over a moment later.
        let mut fd = libc::pollfd {
            fd: slave,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: as above.
        assert_eq!(unsafe { libc::poll(&mut fd, 1, 1000) }, 1);
    };

    terminal::enable_raw_mode().unwrap();
    // The event source is made here: a signal before it is not seen.
    let nothing = next(QUEUED);
    // Both are waiting when the next read starts, the resize first.
    // SAFETY: its handler is the event source's.
    unsafe { libc::raise(libc::SIGWINCH) };
    press(b"a");
    let both = [next(WAIT), next(WAIT)];
    // What is queued is seen by the short wait too.
    press(b"bc");
    let queued = [next(WAIT), next(QUEUED)];
    terminal::disable_raw_mode().unwrap();
    // Before any panic, which is told there.
    // SAFETY: as above.
    unsafe { libc::dup2(stdout, 1) };

    assert_eq!(nothing, None);
    assert!(
        both.iter().any(|e| matches!(e, Some(Event::Resize(..)))),
        "no resize: {both:?}"
    );
    assert!(both.iter().any(|e| is_key(e, 'a')), "the key was not read: {both:?}");
    assert!(is_key(&queued[0], 'b') && is_key(&queued[1], 'c'), "{queued:?}");
}
