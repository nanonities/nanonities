//! What can go wrong with the files of a project. An error on a file names it.
//! The cause is in the message, not in `source()`: so it is there however the
//! error is printed, and only once.

use crate::domain::nitty::{DIR, NittyId, WrongState};
use crate::store::held::BadOffer;
use crate::store::record::BadRecord;
use crate::store::topics::{BadTopicName, Id};
use std::io;
use std::path::{Path, PathBuf};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no {DIR}/ here or above; run `n8s init` at the project's root")]
    NoProject,
    #[error("{doing} {}: {why}", .path.display())]
    File {
        /// `reading`, `writing`: what was tried.
        doing: &'static str,
        path: PathBuf,
        why: io::Error,
    },
    #[error("moving {} to {}: {why}", .from.display(), .to.display())]
    Move { from: PathBuf, to: PathBuf, why: io::Error },
    #[error("{}: {why}", .path.display())]
    Record { path: PathBuf, why: Box<BadRecord> },
    #[error("{}: {why}", .path.display())]
    Offer { path: PathBuf, why: BadOffer },
    #[error("{doing} {}: {why}", .path.display())]
    Toml {
        doing: &'static str,
        path: PathBuf,
        why: Box<toml::de::Error>,
    },
    #[error(transparent)]
    ToToml(#[from] toml::ser::Error),
    #[error(transparent)]
    ToJson(#[from] serde_json::Error),
    #[error("reading the hook's JSON: {0}")]
    HookJson(serde_json::Error),

    #[error("no nitty {0}")]
    NoNitty(NittyId),
    #[error(transparent)]
    WrongState(#[from] WrongState),
    #[error("the note is empty")]
    EmptyNote,

    #[error("no topic {0}")]
    NoTopic(Id),
    #[error("nitty {0} is not in a topic: only a top-level nitty is")]
    NotInATopic(NittyId),
    #[error(transparent)]
    BadTopicName(#[from] BadTopicName),
    #[error("there is already a {}: choose another name, or move the chats there", .0.display())]
    TopicExists(PathBuf),

    #[error(transparent)]
    BadConfig(Box<toml::de::Error>),
    #[error("{0} is not on one line")]
    NotOnOneLine(String),
    #[error("{0} could not be changed in the configuration; edit it by hand")]
    CannotChange(String),

    #[error("the similarity model: {0}")]
    Model(String),
    #[error("no folder for caches: neither XDG_CACHE_HOME nor HOME is set")]
    NoCache,
}

/// Gives an I/O error the file it is about.
pub(crate) trait OnFile<T> {
    fn on(self, doing: &'static str, path: &Path) -> Result<T>;
}

impl<T> OnFile<T> for io::Result<T> {
    fn on(self, doing: &'static str, path: &Path) -> Result<T> {
        self.map_err(|why| Error::File {
            doing,
            path: path.to_path_buf(),
            why,
        })
    }
}
