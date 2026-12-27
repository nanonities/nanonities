//! What the user corrected, one line of JSON each in
//! `.nanonities/similarity.jsonl`: a line kept where n8s would have cut it, or
//! a chat moved to another place. They are the cases to test another model or
//! other scores with. Nothing reads them here, and nothing sends them.

use crate::domain::clock;
use crate::domain::nitty::NittyId;
use crate::store::Store;
use serde::Serialize;
use std::fs::OpenOptions;
use std::io::Write;

const FILE: &str = "similarity.jsonl";

#[derive(Debug, Serialize)]
#[serde(tag = "case", rename_all = "snake_case")]
pub enum Case<'a> {
    /// The line stayed in the chat it was typed in.
    Kept { chat: NittyId, line: &'a str },
    /// A new prompt was not split.
    KeptWhole { line: &'a str },
    /// None is the top level.
    Moved {
        chat: NittyId,
        from: Option<NittyId>,
        to: Option<NittyId>,
    },
}

/// What the user does goes on when it cannot be written.
pub fn add(store: &Store, case: &Case) {
    #[derive(Serialize)]
    struct Dated<'a> {
        at: u64,
        #[serde(flatten)]
        case: &'a Case<'a>,
    }
    let at = clock::millis();
    let Ok(mut line) = serde_json::to_string(&Dated { at, case }) else {
        return;
    };
    line.push('\n');
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(store.dir().join(FILE))
    {
        let _ = f.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_case_is_a_line() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::init(dir.path()).unwrap();
        let chat = NittyId(3);
        add(&store, &Case::Kept { chat, line: "a\nb" });
        let to = Some(NittyId(1));
        add(&store, &Case::Moved { chat, from: None, to });
        let text = std::fs::read_to_string(store.dir().join(FILE)).unwrap();
        let cases: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!((&cases[0]["case"], &cases[0]["line"]), (&"kept".into(), &"a\nb".into()));
        assert_eq!((&cases[1]["case"], &cases[1]["to"]), (&"moved".into(), &1.into()));
    }
}
