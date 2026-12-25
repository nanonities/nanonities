//! The band above the timeline: how high it is, and whether the map (`map.rs`)
//! or the statistics (`stats_box.rs`) have it. Both panes turn them on and off,
//! by a file each in `.nanonities/`.

use crate::store::Store;
use anyhow::Result;
use ratatui::layout::Rect;
use std::fs;
use std::io::ErrorKind;

/// The band with its heading and its lower edge: about what four recent chats
/// take on the left. With fewer lanes the map is lower.
pub const HEIGHT: u16 = 12;
/// What the conversation, the asks and the input keep: in a lower window the
/// band is not drawn.
pub const REST: u16 = 18;

const MAP: &str = "map";
const STATS: &str = "stats";

/// Whether the window has the rows for it.
pub fn fits(area: Rect) -> bool {
    area.height >= HEIGHT + REST
}

/// Not while the statistics have the band.
pub fn has_map(store: &Store) -> bool {
    store.dir().join(MAP).exists() && !has_stats(store)
}

pub fn has_stats(store: &Store) -> bool {
    store.dir().join(STATS).exists()
}

/// Shows or hides the map; the next start finds it as it is left. It takes the
/// band back from the statistics. Gives back whether it is on now.
pub fn toggle_map(store: &Store) -> Result<bool> {
    let on = !has_map(store);
    if on {
        fs::write(store.dir().join(MAP), "")?;
        remove(store, STATS)?;
    } else {
        remove(store, MAP)?;
    }
    Ok(on)
}

/// Opens or closes the statistics. The map's own file stays, so closing brings
/// the map back. Gives back whether they are open now.
pub fn toggle_stats(store: &Store) -> Result<bool> {
    let open = !has_stats(store);
    if open {
        fs::write(store.dir().join(STATS), "")?;
    } else {
        remove(store, STATS)?;
    }
    Ok(open)
}

fn remove(store: &Store, file: &str) -> Result<()> {
    match fs::remove_file(store.dir().join(file)) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_has_one_of_the_two() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::init(d.path()).unwrap();
        let on = || (has_map(&store), has_stats(&store));
        assert!(toggle_stats(&store).unwrap());
        assert_eq!(on(), (false, true));
        assert!(!toggle_stats(&store).unwrap());
        assert_eq!(on(), (false, false));
        // Closing brings the map back.
        toggle_map(&store).unwrap();
        toggle_stats(&store).unwrap();
        assert_eq!(on(), (false, true));
        toggle_stats(&store).unwrap();
        assert_eq!(on(), (true, false));
        // The map's own switch takes the band back.
        toggle_stats(&store).unwrap();
        assert!(toggle_map(&store).unwrap());
        assert_eq!(on(), (true, false));
    }
}
