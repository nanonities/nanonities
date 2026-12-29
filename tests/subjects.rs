//! Subject changes on ordinary projects, as a stranger has them: n8s is
//! installed from the packaged crate, with an empty home, no configuration and
//! a new project. The invented lines of `subjects/` are played through it:
//!
//!     cargo test --test subjects -- --ignored --nocapture
//!
//! It downloads the similarity model (640 MB), as the first start of n8s does.
//! With `HF_HOME` set, the model is taken from there, or kept there.

mod common;

use nanonities::app::alike::{Chats, Until};
use nanonities::app::create::{create_from, first_message};
use nanonities::app::ctx::Ctx;
use nanonities::app::shift::placement;
use nanonities::app::tmux::{Socket, Tmux};
use nanonities::domain::classify;
use nanonities::domain::harness::Harness;
use nanonities::domain::nitty::{Nitty, NittyId, Session};
use nanonities::domain::text::{title_of, words};
use nanonities::harness::thread;
use nanonities::store::Store;
use nanonities::store::embedding::{self, Alike};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The most follow-ups that may be separated, in percent.
const WRONG_MAX: usize = 5;
/// The default of `[shift] min_words`.
const MIN_WORDS: usize = 4;

#[derive(Debug, Deserialize)]
struct Project {
    line: Vec<Line>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    chat: u32,
    is: Is,
    says: String,
    #[serde(default)]
    reply: String,
    /// Of a new subject that is talked about further: its chat.
    opens: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Is {
    Start,
    Same,
    New,
}

fn projects() -> Vec<(String, Project)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/subjects");
    let mut files: Vec<PathBuf> = fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()).collect();
    files.retain(|f| f.extension().is_some_and(|e| e == "toml"));
    files.sort();
    files
        .iter()
        .map(|f| {
            let name = f.file_stem().unwrap().to_string_lossy().into_owned();
            let project = toml::from_str(&fs::read_to_string(f).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
            (name, project)
        })
        .collect()
}

/// A mistake in a file would be counted as one of n8s.
#[test]
fn the_conversations_are_complete() {
    let all = projects();
    assert!(all.len() >= 6);
    for (name, p) in &all {
        let mut chats = Vec::new();
        for l in &p.line {
            let at = format!("{name}: {}", l.says);
            assert_eq!(l.is == Is::Start, !chats.contains(&l.chat), "{at}");
            assert!(l.opens.is_none() || l.is == Is::New, "{at}");
            assert_eq!(l.reply.is_empty(), l.is == Is::New && l.opens.is_none(), "{at}");
            for new in (l.is == Is::Start).then_some(l.chat).into_iter().chain(l.opens) {
                assert!(!chats.contains(&new), "{at}");
                chats.push(new);
            }
        }
        assert_eq!(name.ends_with("-one"), chats.len() == 1, "{name}");
    }
}

fn run(what: &str, command: &mut Command) -> String {
    let out = command.output().unwrap();
    assert!(out.status.success(), "{what}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// n8s as a stranger has it; all of it is in one temporary folder.
struct Installed {
    binary: PathBuf,
    home: PathBuf,
    dir: tempfile::TempDir,
}

impl Installed {
    /// Packs the crate as it is published, and installs that. What is built is
    /// kept in `target/tmp`, so only the first time takes minutes.
    fn new() -> Installed {
        let dir = tempfile::tempdir().unwrap();
        let built = Path::new(env!("CARGO_TARGET_TMPDIR")).join("subjects");
        let cargo = || {
            let mut c = Command::new(env!("CARGO"));
            c.arg("--quiet");
            c
        };
        let package = concat!(env!("CARGO_PKG_NAME"), "-", env!("CARGO_PKG_VERSION"));
        run(
            "packing the crate",
            cargo()
                .args(["package", "--allow-dirty", "--no-verify", "--package"])
                .arg(env!("CARGO_PKG_NAME"))
                .args(["--manifest-path", concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")])
                .arg("--target-dir")
                .arg(&built),
        );
        run(
            "unpacking the crate",
            Command::new("tar")
                .arg("-xzf")
                .arg(built.join("package").join(format!("{package}.crate")))
                .arg("-C")
                .arg(dir.path()),
        );
        let root = dir.path().join("installed");
        run(
            "installing the crate",
            cargo()
                .args(["install", "--locked", "--path"])
                .arg(dir.path().join(package))
                .arg("--root")
                .arg(&root)
                .arg("--target-dir")
                .arg(&built),
        );
        let home = dir.path().join("home");
        fs::create_dir(&home).unwrap();
        Installed {
            binary: root.join("bin/n8s"),
            home,
            dir,
        }
    }

    /// The installed binary in `project`, with nothing of this user's settings.
    fn n8s(&self, project: &Path) -> Command {
        let mut c = Command::new(&self.binary);
        c.current_dir(project).env_clear().env("HOME", &self.home);
        for kept in ["PATH", "HF_HOME"] {
            if let Some(v) = std::env::var_os(kept) {
                c.env(kept, v);
            }
        }
        c
    }

    /// The library in this process looks where the installed binary does.
    fn share_home(&self) {
        // SAFETY: the only other test of this file is not run with `--ignored`,
        // and no thread was started.
        unsafe {
            std::env::set_var("HOME", &self.home);
            for name in ["XDG_CACHE_HOME", "XDG_CONFIG_HOME"] {
                std::env::remove_var(name);
            }
        }
    }

    /// Waits for the first download of the model.
    fn wait_for_model(&self) {
        embedding::enable(self.binary.clone());
        let end = Instant::now() + Duration::from_mins(30);
        while !matches!(
            embedding::scores("a line", &["a text".into()], 1, embedding::FOR_A_LINE),
            Alike::Scores(s) if s[0].is_some()
        ) {
            assert!(Instant::now() < end, "the similarity model did not come");
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

impl Drop for Installed {
    /// The process with the model ends when its binary is replaced; without
    /// that it would hold 1.2 GB for ten more minutes.
    fn drop(&mut self) {
        let new = self.dir.path().join("new");
        if fs::write(&new, "")
            .and_then(|()| fs::rename(&new, &self.binary))
            .is_err()
        {
            return;
        }
        let lock = self.home.join(format!(".cache/nanonities/{}.lock", embedding::MODEL));
        for _ in 0..100 {
            if File::open(&lock).map_or(true, |f| f.try_lock().is_ok()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        eprintln!("the similarity process still runs");
    }
}

/// A chat while its lines are played.
struct Chat {
    id: NittyId,
    /// The user's lines, as the transcript has them.
    lines: Vec<String>,
    reply: String,
}

/// A project of the stranger.
struct Player<'a> {
    n8s: &'a Installed,
    ctx: Ctx,
    chats: BTreeMap<u32, Chat>,
    /// How often a score did not come in time.
    late: usize,
}

impl Player<'_> {
    fn new<'a>(n8s: &'a Installed, name: &str) -> Player<'a> {
        let root = n8s.dir.path().join(name);
        fs::create_dir(&root).unwrap();
        run("n8s init", n8s.n8s(&root).arg("init"));
        // Its socket: nothing here starts a tmux server.
        let tmux = Tmux {
            socket: Socket::Path(root.join("no-tmux").display().to_string()),
            session: name.to_string(),
        };
        let ctx = Ctx::with(Store::find(&root).unwrap(), tmux, None, n8s.binary.clone()).unwrap();
        Player {
            n8s,
            ctx,
            chats: BTreeMap::new(),
            late: 0,
        }
    }

    /// The user opens a chat with `l`.
    fn start(&mut self, l: &Line) {
        let n = create_from(&self.ctx.store, None, &title_of(&l.says), &l.says, None).unwrap();
        self.opened(l.chat, n, &l.reply);
    }

    /// `l` left its chat and opens one, as `shift::accept` does it.
    fn open(&mut self, chat: u32, l: &Line) {
        let store = &self.ctx.store;
        let from = store.get(self.chats[&l.chat].id).unwrap();
        let parent = placement(&self.ctx, &from, &l.says);
        let seed = format!("New subject, from nitty {} \"{}\".\n\n{}", from.id, from.title, l.says);
        let n = create_from(store, parent, &title_of(&l.says), &seed, Some(from.id)).unwrap();
        self.opened(chat, n, &l.reply);
    }

    fn opened(&mut self, chat: u32, n: Nitty, reply: &str) {
        let session = format!("00000000-0000-4000-8000-{:012}", n.id.0).parse().unwrap();
        let n = self
            .ctx
            .store
            .start(n.id, Session::on(Harness::Claude, session))
            .unwrap();
        let first = first_message(&self.ctx.store, &n);
        self.chats.insert(
            chat,
            Chat {
                id: n.id,
                lines: Vec::new(),
                reply: String::new(),
            },
        );
        self.said(chat, &first, reply);
    }

    /// One turn, in the transcript too, where the other chats are read from.
    fn said(&mut self, chat: u32, line: &str, reply: &str) {
        let c = self.chats.get_mut(&chat).unwrap();
        c.lines.push(line.to_string());
        c.reply = reply.to_string();
        let store = &self.ctx.store;
        let path = thread::path_of(&store.root, &store.get(c.id).unwrap()).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut to = File::options().append(true).create(true).open(path).unwrap();
        let user = serde_json::json!({"type":"user","message":{"role":"user","content":line}});
        let agent = serde_json::json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":reply}]}});
        writeln!(to, "{user}\n{agent}").unwrap();
    }

    /// What the installed n8s says of a line typed in `chat`: `same`, `shift`
    /// or `split`. A line without its scores in time is asked about again.
    fn judge(&mut self, chat: u32, line: &str) -> String {
        let c = &self.chats[&chat];
        let waits = self.ctx.store.get(c.id).unwrap().file("late-lines.json");
        let input = serde_json::json!({"lines": c.lines, "reply": c.reply, "message": line}).to_string();
        for _ in 0..30 {
            let mut child = self
                .n8s
                .n8s(&self.ctx.store.root)
                .args(["classify", &c.id.to_string()])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "judging {line}");
            if !waits.exists() {
                return String::from_utf8(out.stdout).unwrap().trim().to_string();
            }
            fs::remove_file(&waits).unwrap();
            self.late += 1;
        }
        panic!("no score for {line}");
    }

    /// Why: the words that kept the line, or its best scores in its own
    /// conversation and in another chat.
    fn why(&self, chat: u32, line: &str) -> String {
        let c = &self.chats[&chat];
        if words(line) < MIN_WORDS {
            return "short".into();
        }
        if classify::is_closing(line) {
            return "closing".into();
        }
        if classify::is_answer(line, &c.reply)
            || classify::is_yes_no(line, &c.reply)
            || classify::points_back(line, &c.reply)
        {
            return "answer".into();
        }
        let chats = Chats::read(&self.ctx.store).unwrap();
        let home = chats.home(c.id, line, classify::reply_lines(&c.reply, MIN_WORDS));
        match chats.score(c.id, line, home, Until::for_a_line()) {
            Some(s) => {
                let other = s.other().map_or("-".into(), |o| format!("{o:.2}"));
                format!("home {:.2} other {other}", s.home)
            }
            None => "no score".into(),
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct Count {
    new: usize,
    caught: usize,
    same: usize,
    separated: usize,
}

impl Count {
    fn add(&mut self, is: Is, left: bool) {
        let (all, moved) = match is {
            Is::New => (&mut self.new, &mut self.caught),
            _ => (&mut self.same, &mut self.separated),
        };
        *all += 1;
        *moved += usize::from(left);
    }

    fn told(self, name: &str) -> String {
        format!(
            "{name:<12} new subjects caught {:>2} of {:>2}   follow-ups separated {:>2} of {:>3}\n",
            self.caught, self.new, self.separated, self.same
        )
    }
}

/// Every line is judged in the conversation as its label says it went on, so a
/// wrong verdict does not change the lines after it.
#[test]
#[ignore = "installs n8s, and downloads the similarity model"]
fn a_stranger_gets_new_subjects_cut() {
    let n8s = Installed::new();
    n8s.share_home();
    n8s.wait_for_model();
    let (mut total, mut table, mut every, mut late) = (Count::default(), String::new(), String::new(), 0);
    for (name, project) in projects() {
        let mut player = Player::new(&n8s, &name);
        let (mut count, mut wrong) = (Count::default(), String::new());
        for l in &project.line {
            if l.is == Is::Start {
                player.start(l);
                continue;
            }
            let verdict = player.judge(l.chat, &l.says);
            let (left, why) = (verdict != "same", player.why(l.chat, &l.says));
            count.add(l.is, left);
            total.add(l.is, left);
            writeln!(every, "{name}\t{:?}\t{verdict}\t{why}\t{}", l.is, l.says).unwrap();
            if left != (l.is == Is::New) {
                let what = if left { "separated" } else { "missed" };
                writeln!(wrong, "  {what:<9} ({why}): {}", l.says).unwrap();
            }
            match (l.is, l.opens) {
                (Is::New, Some(chat)) => player.open(chat, l),
                (Is::New, None) => {}
                _ => player.said(l.chat, &l.says, &l.reply),
            }
        }
        table.push_str(&count.told(&name));
        table.push_str(&wrong);
        late += player.late;
    }
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join("subjects.tsv");
    fs::write(&file, every).unwrap();
    println!("{table}{}", total.told("all"));
    println!(
        "scores that did not come in time: {late}\nevery line: {}",
        file.display()
    );
    assert!(
        total.separated * 100 <= total.same * WRONG_MAX,
        "more than {WRONG_MAX}% of the follow-ups were separated"
    );
}
