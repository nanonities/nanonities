# n8s — how n8s is designed and built

The n8s topic's file (Shared knowledge points 7–9, in
`nanonities/kinds/talk.md`). The root holds the terms, Shared knowledge point 1 and the
working rules for every chat; `nanonities/kinds/talk.md` holds the model,
the rest of shared knowledge, the brainstorm rules and open points 1, 20,
21. A section named here without a file is in one of the two. The marks **Decided**, **Proposed** and **Earlier draft**
mean what the root says.

Before a session is cleared, every decision it made about n8s itself
must be written here.

Decided (2026-12-24, nitty 140): this file holds only what is current:
decisions, open points, and how things work now. Finished build history
and old measurements go to `HISTORY.md` next to it, which is read only
when needed. It is tidied by hand; no tool shrinks it.

## The slice (decided 2026-12-22)

The model-facing unit is a slice, not a prompt and not an open-ended
thread. A box per line is rejected: a small warm session that already
holds the work is the cheap state.

1. One session holds one subject while its context is still small. It is
   abandoned, not resumed, when the next line is a new subject, or when
   the context has crossed a budget. Compaction inside a slice is the
   harness's own business. It is not the cut: it leaves one transcript
   and no node to branch from.
2. The user does not manage the cut, except to refuse it. Same subject,
   under budget: the line goes to the harness. New subject: the line is
   withheld, one key confirms the new nitty, and the current session
   never receives it. Over budget: the session writes a handoff while
   the context is still cached, then the line goes to the child. One key
   means stay. The default is the cut. The chat being left stays open.
3. The seeds differ. A subject cut's seed is the user's line plus the
   names of two chats (Subject shift, "The tree", d). A budget cut's seed is the handoff just written
   (files changed, what is left, decisions) plus the user's line.
4. Where you type does not move. The new nitty's pane is swapped into
   the main area. The swap may be visible. A composer that hides the
   harness was not part of this decision; The composer, below, adds it.
5. A live process is 1:1 with a hot slice, never with two threads.
   Resume is allowed only inside the same slice, when the process died.
   Resume across a cut is wrong. A cap on live processes is open point 6,
   not this cut.
6. Writing in the prompt continues the slice, not one session for as
   long as you type (Closing point 2). Subject shift is the product. The
   sidebar without it is a launcher.
7. The budget cut, for pi and claude. A line judged the
   same subject, sent while the context is at or over `[budget] cut`
   (100k tokens; 0 turns it off), waits one second
   as a subject cut does (`Alt+Shift+s` stays, also while the handoff is
   written); then n8s types the handoff prompt (`harness::handoff_prompt`,
   never judged), keeps the line in `handoff-wait`, and once the session
   has written `handoff.md` a child of the same nitty opens, seeded with
   the handoff and the line. A subject cut wins over a budget cut. The
   row's `%` turns yellow at `[budget] warn` (70k), red at the cut.
   Decided (2026-12-23, nitty 62): the budget is in tokens, not a percent
   of the window, which no session of a 1M window reached. Why 100k:
   simulated on 442 transcripts, it saves about 44% of the context sent
   (140k: 36%, 200k: 26%). When pi reports only a percent, it is taken of
   200k. A model whose window is under 100k is never cut.

Decided (2026-12-24, nitty 135; built for claude in nitty 136, `src/app/relay.rs`):

8. The relay: a budget cut inside a turn. Point 7 checks only when the user
   sends a line, but a build is one long turn: nitty 132 reached 181k.
   - After every tool call n8s checks the context. At 120k tokens it asks
     the session to finish its step, commit in its worktree, write
     `handoff.md` and end its turn. At 150k it refuses every tool except
     what the commit and the handoff need.
   - n8s then opens the next session by itself, seeded with the handoff
     and going on in the same worktree, in the same conversation.
   - The cut between the user's lines stays at 100k (point 7).
   - The build's instructions say to keep file reads and command output
     short.
   - claude first, then pi. pi is still open.
   - Built: `[budget] relay` and `stop`, 0 turns each off. Hooks
     `claude-after` and `claude-before` run for every tool; subagents' calls
     are ignored. The file `relay` in the nitty's folder keeps the state; a
     new line of the user's clears it. The child opens only when the turn
     ended with a `handoff.md` that has a section `## Next` with work in it,
     so a finished task starts none. Alt+Shift+s on a budget cut also holds
     off the relay for that turn. No relay when the first request already
     takes three quarters of the limit, and no limit in the last fifth of
     the model's window.
   - claude writes its transcript late, so the request can come one step
     after the limit.
   - Why not lower: replayed on 37 sessions (today's cost = 100, 15k
     reread assumed), a cut at 50k costs 282, at 70k 128, at 100k 106, at
     120k 101. The relay bounds the length of a build, it does not save
     money; reading less does.

Decided (2026-12-25, nitty 233):

9. The read guard. Point 8 is not lowered, and the user's own words are
   not summarized. Before a tool runs, n8s refuses a large file read or a
   command that would dump a lot of text, and tells the model to read a
   small part. Claude and pi. The size is a starting value, not a
   measurement.
   Built (nitty 234, `src/app/read_guard.rs`): one rule, both harnesses.
   A read with no limit, or a limit over 200 lines, is refused when the
   file is over 16,000 bytes. A command that prints such a file (`cat` and
   the like), asks `head` or `tail` for more than 200 lines, or prints a
   long `sed` range, is refused unless a later `head`, `tail` or `wc`
   keeps the output small. 200 lines and 16,000 bytes are starting values,
   not a measurement. A command whose size is not known before it runs
   (`rg`, `git log`, `cargo test`) is not refused. An image is not a text
   read. Claude: `before_tool` and `n8s claude-before`, a `PreToolUse`
   deny, including a subagent's call. Pi: `tool_call` in `pi-shift.ts`,
   which calls `n8s read-guard` and can block before the tool runs.

## The composer (decided 2026-12-22)

n8s hides the harness's screen and draws the conversation itself. This
replaces UI point 1's thread panel and its channel/message/thread
mapping in the view. Architecture point 1 still holds: the harness
runs, headless; a harness of our own is a later option.

Decided:

1. Decided (2026-12-23, nitty 49): the right pane is one timeline, a
   single scroll of all conversations (point 18), of every topic, the last
   opened at the bottom (point 21). A cut never replaces the screen: the
   new chat goes on below. The logic underneath (subject shift,
   placement, a new session) does not change.
   One input, always at the bottom, names its target (`→ title`, without
   the id): the last block's chat by default, another when one is selected
   in the timeline or in the left pane. Subject shift still judges each
   line.
   Why: with one session per screen, a cut made the conversation vanish,
   and the user felt lost.
2. The left pane is the index: a click brings the timeline to the chat.
   How chats fold: point 12.
3. (Rows and breadcrumb: `n8s view` as built; the timeline of point 1
   replaces them in the right pane.) The list stays flat, as in Slack. A nitty's children
   are new rows in the list, not rows nested in the expanded
   thread. Decided (2026-12-22, nitties 13 and 15): collapsed rows show
   their depth with an indent of at most 3 steps, and a `↳5` mark past
   that. The expanded thread moves flush left at full width, whatever its
   depth, with one breadcrumb line above it (`# topic › 4 › 9 › 17`),
   as an outliner zooms into a node. Esc or `←` collapses it back into
   its place. The tree has no depth limit (UI point 2).
4. Topics are groups the embedding makes by similarity, not nitties:
   no session, no seed.
5. The headless drive. Its steps are built: a) the timeline, b) claude,
   c) pi (how: `HISTORY.md`). Behind `headless = true`,
   off by default, on for this project: the right side is one timeline
   with one input that names its target
   (`src/ui/{home,timeline}.rs`, `src/app/headless.rs`,
   `src/harness/{drive,drive_claude,drive_pi}.rs`); claude
   runs with `-p` and stream-json in a hidden pane, pi with `--mode rpc`;
   n8s judges each line before the harness has it; Alt+Shift+r opens the
   harness's own screen and back, never both at once. A harness without a
   driver keeps its own screen. With `headless` off, the read-only
   timeline is a pane over the upper half of the right side.
   Permission prompts arrive only with `--permission-prompt-tool stdio`,
   which `--help` does not list (claude 2.1.357). Risk: `-p` skips
   claude's folder-trust dialog. A line written during a
   turn waits for its end; `/clear` is refused (changed by point 23), since it would change the
   session. Not built: image paste.
   Decided (2026-12-27, nitty 272; built in 273): the timeline styles
   the harness's replies as Markdown, never the user's prompts or tool
   lines. `pulldown-cmark` parses, `src/ui/markdown.rs` makes the lines.
   A single line break stays one; code blocks have no box, so a copy
   stays clean; links show their address; no syntax colours for now.
   Proposed (built this way, not confirmed): Alt+Shift+PageUp scrolls the
   timeline from anywhere; more than 3 tool calls in a row fold to a
   count and the last one.
   `n8s view` (claude transcripts only; a pi nitty shows its seed and
   return): rows in tree order, one thread open at a time.
   Decided (2026-12-23, nitty 68): a permission is asked
   in plain words. First what the chat wants, after the action ("67 wants
   to run a command. Allow it?", "wants to edit `<file>`"), then the
   model's description, then the command on one grey line. alt+v or a
   click opens the full text, scrollable, and closes it. The timeline
   shows only the short line. The description is the model's and nothing
   checks it: a short command is always shown whole, and a shortened one
   says so.
   Decided (2026-12-24, nitty 124): what is grey shows while the chat
   works, and hides once the
   answer is there. As built: the steps of an answered turn become one
   grey line under the prompt, `▸ 14 steps`; a click opens (`▾`) and
   hides them. Steps are the tool calls and the one-line remarks between
   them; longer text stays, since it may be an answer given before the
   chat went on working. A turn without an answer (interrupted) hides
   nothing. `n8s view` and the harness's own screen are unchanged.
   Decided and built (2026-12-28, nitty 319): a task that n8s wrote (a
   build's `Next`, what a relay left) shows whole until something follows
   it, then becomes `▸ 6 task lines · click to expand`; a click opens and
   hides it. Tasks of one or two rows, and the user's own prompts, stay
   whole. Colours: the user's prompts are grey text in a box like the input's,
   with a darker grey border; the border of the focused input is light grey.
   A task that n8s wrote has no box.
6. Decided (2026-12-22, nitty 25; `src/store/topics.rs`): groups stay still. A
   new top-level nitty joins the topic holding its most similar nitty when
   the similarity reaches `[shift] join_above` (0.66), or opens a new
   topic. Changed (2026-12-27, nitty 302): chats regroup by
   themselves (Subject shift, "Regrouping"). A
   topic takes its first nitty's title. Without the model, each
   top-level nitty gets its own topic. `n8s view` shows
   a `# topic` heading with its nitties one step in; its
   breadcrumb starts at the topic. By hand: `n8s topic list`,
   `n8s topic move <nitty> [<topic>]`, `n8s topic rename
   <topic> <title>`.

Proposed (nitty 11, not confirmed point by point):

7. A closed nitty's thread ends with its return; writing there reopens
   it (Closing point 2).
8. (Built: point 5. The flags first considered are in `HISTORY.md`.)
9. n8s reads the line before any harness, one path for every harness;
   tmux is needed only to keep processes alive (open point 11). What this
   made unnecessary is in `HISTORY.md`.
10. (Built, but for what point 5 names as not built. The first list is in
    `HISTORY.md`.)
11. (Replaced by points 18 and 19: no divider, no `above.md`; see
    `HISTORY.md`.)

Decided (2026-12-23, nitty 64; built and merged in nitty 66):

12. The timeline is an accordion, in headless mode. "Chat" here means
    conversation (point 18). tmux panes must fit the window, so stacked
    harness screens cannot scroll as one plane; no minimum height is
    needed, since an open chat takes the height of its text.
    - Sending a new prompt folds every other chat to one line: mark, id,
      prompt (cut with `…`), state. Open, a chat shows its whole prompt.
    - One chat open at a time (nitty 91): choosing a chat, with a click,
      with `alt+↑/↓` or in the left pane, opens it, aims the input
      at it and folds every other one.
    - Writing in a chat or opening it moves it to the bottom (point 21).
    - A scroll bar on the right edge whenever there is more than fits;
      click and drag work.
    - `alt+↑/↓` (UI point 28) go to the chat above or below in the timeline's
      order, open it and aim the input at it. With a harness's own screen
      in the main area they walk the sidebar's list.
13. A sidebar, timeline or home pane left running from an older build is
    restarted when the workspace is opened or repaired (`Tmux::tidy`): it
    carries `@n8s_build`, the size and time of the binary it was started
    from; one that differs from the file there now, or has none, is
    restarted. Never the pane that calls, nor a chat's. Timelines in
    hidden windows end; extra chats in the workspace window go to hidden
    windows, still running. (The fault behind it: `HISTORY.md`.)

Decided (2026-12-23, nitty 70; built in nitty 66):

14. The accordion's details: a folded line shows the chat's first prompt;
    after a restart only the chat the input writes to is open; a click on
    an open chat's heading aims the input at it and does not fold it; the
    keyboard stays where it is on `alt+↑/↓`. The read-only pane
    (`headless` off) has one block per chat too, but no folding and no bar.

Decided (2026-12-23, nitties 67 and 71; built, merged into main in
nitty 84):

15. Closing, writing and shortcuts on the right side, in headless mode:
    - Closing a chat folds it to its grey line, and the input becomes a
      new prompt, so there is always somewhere to write. Writing in a
      closed chat still goes on there (reopen).
    - The keys are on the key bar, not in the panes (the status bar, UI
      point 15a). Which keys: UI points 26 to 34; plain letters are no
      longer commands in the sidebar.
    - A clickable `✕` at the top right of the input box closes the chat
      the box names; each open chat's heading in the timeline has one too.
      The box's status text (chat, harness, state) is on its lower edge.
    - The line under the input reports the result ("66 closed", "a turn
      is running: again to cut it and close"), whichever side or key asked.
      On a closed chat, `alt+x` or `✕` folds it and gives a new prompt.

Decided (2026-12-23, nitties 73 and 82; built in nitty 83, merged
into main in nitty 84):

16. Permissions, in headless mode.
    - One queue for all chats: whichever chat the input names, what any
      chat asks shows above the input, one at a time, with the count and
      the chat's id. Answering shows the next; the target and the draft
      do not change. The model's questions are in the queue too.
    - Keys, always the same: alt+y yes, once; alt+a yes to everything in
      that chat until its current turn ends; alt+shift+a the same for all
      chats running now; alt+n no. No separate pane: it would be empty most
      of the time. A key opens the full list when several wait.
    - alt+g (nitty 82): yes to this kind of command (`cargo test …`) in
      every chat, from now on; what already waits and matches is answered
      too. The kind is shown before the key is pressed. n8s keeps these
      approvals in one list, which can be viewed and deleted from. A
      combined command passes only when every part is approved. It replaces
      saving claude's suggested rule, often the exact command, which never
      matches again.
    - n8s gives the auto-yes itself and saves no rule in claude's settings.
      It never answers a question. The chat shows `auto-yes`, and a key
      turns it off.
    - Always asked, even under auto-yes or alt+g: `git push`, `sudo`, `rm -r`
      outside the project. It matches text: it catches accidents, it is
      not a security barrier.
    - Decided (nitty 96, built in nitty 94): alt+a and alt+shift+a also
      answer the always-asked command on screen, since it was asked; the
      next such one is asked again. The answer keys work with the keyboard
      in the left pane too; alt+shift+n there is still the new prompt.
    - A red `!` marks a chat blocked on an answer, in the sidebar and the
      timeline, with a count at the top of the sidebar. `◆` only means
      that the turn is over and it is the user's move.
    - `permission_mode` in `config.toml` is passed to claude; not set by
      default. claude's `auto` mode works headless (tried with 2.1.357), but
      claude then decides alone and does not ask n8s: `git push` and
      `rm -rf` outside the project ran without a question. The always-asked
      list holds only for what claude asks.
    - Decided (nitty 106): auto mode is turned on for this project, and a
      `PreToolUse` hook for `Bash` (`n8s claude-gate`, `approve::gate`) that
      n8s installs in its claude chats answers "ask" for the always-asked
      commands, so those still come to the queue. It never allows; what it
      cannot read, or a hook that cannot run, is asked. The process that
      opens a chat writes the hook. Left for later: a question at
      n8s's first start in a project that offers auto mode.
    - Decided (nitty 110; built in nitty 111, `src/app/mode.rs`): alt+m, from
      either pane, turns auto mode on or off for the whole project and saves
      it as `permission_mode` in `.nanonities/config.toml`; off is written as
      `"default"`, so it wins over a global `auto`. The status line always
      shows the mode, `auto` or `asks`. Running claude chats switch at once,
      in the middle of a turn too: claude 2.1.357 takes a `control_request`
      `set_permission_mode`, and its `PreToolUse` hook still asks after it.
      A chat in its own screen, or whose driver is of an older build,
      switches at its next start, and n8s names it. No chat goes into auto
      without the `claude-gate` hook in the settings it was started with. pi
      has no permission mode.
    - Decided (nitty 145; built in nitty 146, merged into main):
      fewer false asks. a) A heredoc's
      text is data, not searched for words, unless it feeds a shell
      (`bash <<E`), then it is checked as commands; a script that itself runs
      `git push` is no longer caught, accepted. b) A program named by a
      variable set to plain text in the same command (`T="tmux -S x"; $T …`)
      is followed; any other is still asked. c) `rm -r` below `/tmp` passes
      as inside the project, but not `/tmp` itself or `/tmp/*`. `git push`,
      `sudo` and `rm -r` elsewhere stay always asked. d) The alt+g line
      names only the kinds not approved yet, and when it cannot be offered
      the ask says which part prevents it. No choice per part.
      As built: a variable is followed only when set once, outside blocks,
      and certain to have run; a heredoc in a command that has groups or
      substitutions and a shell is still searched for words, as `<<<` is;
      what is inside `{ …; }` is checked; `/tmp/abc*` is still asked.
      Relative paths are judged from the project's root, not from where the
      session's shell stands.
    - Back in a chat that asks (nitty 81): a click on "waits for your
      answer" aims the input at that chat, the timeline shows the model's
      question whole with its options, and going back to the chat scrolls
      to the end of its turn.
    - As built (nitty 83), details not discussed: alt+l opens the list, a
      click there picks one; alt+o ends every auto-yes; going to a chat that
      asks puts its ask first. Approvals are in `.nanonities/approvals.toml`;
      `n8s approvals` lists them, `n8s approvals remove <kind>` deletes one.
      Only shell commands have a kind, not edits or web fetches; a plan is
      never answered by n8s, as a question is not. Not offered for good:
      variables, substitutions, redirections to files, blocks, and programs
      that run another one (`sh -c`, `xargs`, `env`, `find -exec`). A command
      that starts with `sudo`, an unknown name or an unclear `rm -r` target is
      asked.

Decided (2026-12-23, nitty 85; built and merged into main):

17. While the chat the input names runs, a moving line stands right above
    the input: `✻ Weaving… 1m 05s · 4 tool calls`. The star pulses, a light
    runs over the word; one word per turn, which claims nothing about what
    the harness does. `Sending…` while a line is judged and sent. Not shown
    when the chat stops to ask. The time counts from `since` in
    `drive.json`. No token count: the drivers do not report it mid-turn.

Decided (2026-12-24, nitty 98; `src/store/flow.rs`):

18. (Changed by Subject shift, "The tree", c, built: the right pane
    follows the parent, not this link, which stays for point 19's
    summary.) Conversations. A chat records the chat its line was typed in; chats
    linked this way are one conversation, whatever their place in the tree.
    The tree parent is not used for this: placement goes by meaning, so it
    is often another chat (18 of 38 cuts since nitty 41).
    - Right pane: a conversation is one continuous flow, with no divider,
      id or "new chat" inside it. The block that folds,
      opens and moves to the bottom is the conversation.
    - A line written there goes to its latest chat, wherever the user has
      scrolled. `n` starts another conversation.
    - Decided (2026-12-24, nitty 138): every cut stays in the
      conversation, also when the chat being left ended with a question:
      left alone, it went on asking after the user had answered in the new
      one. The question stays readable above, and an answer goes to the
      latest chat, which can read the conversation. `apart` in `nitty.md`
      is still read and has no effect.
    - Recent chats: one row per conversation (Chats and topics, point 8);
      changed by "The tree", c: one per path (built).
    - During a cut's one-second wait, the line under the input says
      `new context · esc stay`, then it goes away.
    - Proposed, built this way: `x` closes the whole conversation; `n8s close`
      still closes one chat, and so does `x` with `headless` off.
    - As built, not discussed: the link is `from` in `nitty.md`; for older
      chats it is read from the seed's first line. The latest chat is the
      one the user wrote in last. The urgency of marks: `!`, `●`, `◆`, then
      the rest. The heading names the conversation's first chat, the folded
      line its latest. A chat chosen further up can still be answered by
      typing when it asks a question.
19. A new chat is self-contained. It starts with two things: a) a summary
    of the chats it came from, in its context; b) access to their
    conversations as Markdown files. When a line refers to something the
    session does not have ("apply the colour I told you"), it reads the
    nearest one, then the one before, until it finds it; it asks only when
    it is not there or still unclear. "Came from" is point 18's link
    (`from`, where the line was typed), never the tree parent. `n8s find`
    does the search (Subject shift, "The tree", e; built).
    Proposed: n8s writes both without a model.
    As built: each chat's `conversation.md` (prompts and replies, no tool
    calls) is written again when a chat comes out of it; it names the one
    before it. The summary holds each earlier chat's title and its last 8
    prompts, 200 columns each, 4000 bytes in all (starting values).
    Subject shift does not read the header or the seed's first
    line, which name other subjects.

Decided (2026-12-24, nitty 101; built in nitty 102 and
merged into main in nitty 108):

20. Starting empty, in headless mode. `n8s` opens on a new prompt with the
    keyboard, no chat selected, and an empty right pane.
    - The right pane shows only the conversations of this start: those
      written in or chosen since. Older ones are not there, not even
      folded; the left pane lists them all, and choosing one brings it in.
    - The first line is a new prompt: no parent, no summary; its topic is
      found by similarity as always.
    - Until the first line is sent, a grey line offers
      `alt+↑ last conversation`.
    - Nothing is closed or stopped; what any chat asks still shows above
      the input (point 16). Unsent text is kept in the input.
    - Every run of `n8s` is a start, also after `q` or a closed terminal.
      Not a start: the workspace is open in another terminal (the second
      joins it as it is), or a pane restarts after a rebuild.
    - Setting `start = "empty"` (default) or `"last"` (the right pane as it
      was left), global or per project. No popup on closing: closing the
      terminal only detaches tmux, so n8s could not ask, and nothing is
      lost.
    - As built, not discussed: `.nanonities/start` holds the time of the last
      empty start and the chats chosen since; without it nothing is hidden.
      `alt+↑` goes first through what is shown, then brings in the
      hidden conversations, the latest first. In the left pane, with no row
      selected, `↑` or `↓` takes the first one. `"last"` leaves the file
      as it is, so what an earlier empty start hid stays hidden.

Decided (2026-12-24, nitty 87; built in nitty 132 and merged into main):

21. The right pane's order, in headless mode: by when the user last opened
    each conversation, the latest at the bottom, next to the input. It
    replaces the order of the last line written.
    - Opening is: starting it, a click on its folded line, choosing it in
      the left pane, or writing in it. A chat that runs, replies or asks in
      the background does not move.
    - `Alt+Shift+↑/↓` do not reorder, or each step would go back and forth
      between the same two; the conversation moves once a line is written
      in it.
    - A clicked folded line goes to the bottom and the view follows it; it
      no longer opens under the mouse.
    - The times are saved, so the order survives a restart. Without one, a
      conversation counts from the last line written in it.
    - As built, not discussed: the time is the file `opened` in the chat's
      folder, beside `wrote`. In the left pane a click, `↵` or `→` opens; its
      arrows and the wheel only step, so they leave the order. A click on
      the map, or on an ask's line to type an answer, opens too; answering an
      ask does not. A line that waited behind a running turn counts from when
      it was written, and the view no longer jumps to a folded last chat.

22. Decided (2026-12-26, nitty 240; built in nitty 241): the prompt's keys and
    cursor. The cursor is the terminal's own, not a `▏` put into the text,
    which looked like a space. The editing keys are readline's standard
    set, none invented: alt+b/f, ctrl+←/→, alt+d, alt+backspace,
    ctrl+b/f/d/h, ctrl+k, ctrl+y; Home, End, ctrl+a and ctrl+e act on the
    line, ctrl+u cuts back to its start. `~/.inputrc` is not read. ctrl+k
    cuts when the prompt has text and finds a chat when it is empty;
    ctrl+n stays "new chat".
    As built: a line is one the user typed, not one broken on screen; alt's
    words are letters and digits, ctrl+w's end at a space; ctrl+y pastes
    only the last cut, cuts in a row are not joined as in bash; another verb
    bound to ctrl+k in `[keys]` keeps it, with text too (`asked_typing` in
    `src/ui/keys.rs`). The left pane still draws its `▏`.
23. Decided (2026-12-26, nitty 240; built in nitties 242 and 247): slash
    commands.
    `/login` and `/logout` open the harness's own login in a popup.
    `/clear` and `/new` open a new chat, and the old one keeps its session
    (they were refused: point 5). Also `/model`, `/compact`, `/close`,
    `/help`, `/feedback`. Typing `/` lists them and the harness's own,
    filtered: ↑/↓ choose, Tab completes, Esc closes; those that need the
    harness's own screen are marked.
    As built (not discussed):
    - Enter sends what was typed; only after ↑/↓ does it send the chosen
      one. Tab or a click completes to `/name `. Esc on the open list
      does not interrupt a turn.
    - `/clear <text>` and `/new <text>` start the new chat with that text;
      without it the input is for a new chat, on the default harness.
      `/reset` does the same and is not listed.
    - `/login [provider] [--api-key]` and `/logout [provider]` act on the
      harness of the chat the input names; pi without a provider shows its
      list. The result is told under the input.
    - While a question is answered by typing, only n8s's own commands are
      listed, and they are not taken as the answer.
    - The list covers the timeline, never what is asked. A harness's own
      commands are listed once it ran in the project.
    - The drivers still refuse `/clear` and `/new` that come another way.
    - With `headless` off, the new prompt (`compose.rs`) runs the commands
      but has no list.
    - Tried only with a fake claude and a fake pi, never a real login or
      logout.

## Chats and topics (decided 2026-12-23, nitties 41 and 43)

The words are in the root's Terms. These replace whatever below says
otherwise.

1. (Replaced by point 8: one list, no Chats by topic; see `HISTORY.md`.)
2. Position never depends on an agent's activity, only on what the user
   writes. Activity shows only as a mark: running, waiting for you, or
   done.
   Decided (2026-12-23, nitty 47): the marks show the harness's network
   traffic. While bytes flow, `●` is a cyan spinner; `◆` and `↩` keep
   their shape and turn cyan. Real bytes, not the turn: a still `●` may
   be a local tool or a silent model (`src/app/net.rs`).
   Changed (2026-12-25, nitty 174; built in nitties 176 and 182): a chat at
   work must never look dead. Its second line says who works:
    - the model: `model  ↑ 41 KB  ↓ 840 B/s`, live, an arrow lit while
      bytes move that way; `model  quiet 14 s` when none do.
    - a local command: `Bash: cargo test · 1m 20s · cpu 340%`, or `idle`
      for the cpu when its processes use no CPU, disk or network. A
      background job gets the same reading.
    - The mark spins while any of these moves, and stops only at `quiet`
      or `idle`. The line above the prompt on the right says the same.
    - Sampled every 250 ms. During a turn any byte counts (a thinking
      model gets about 40 bytes a second, which the limit of 200 hid);
      outside a turn a small limit stays. Telemetry is not activity.
      Linux only (`ss`, `/proc`); elsewhere all is as before.
    - As built (nitty 176, not discussed): `↑` is the size of the last
      request, `↓` a rate over 2 s. `quiet` starts after 5 s without a
      byte: a model at work was seen to pause for 3.9 s. Telemetry is a
      host name, looked up every 10 min; if that fails its bytes count.
      Of several calls the oldest is named, with `+1`. The time of a call
      that asked starts at the answer. For a `Bash` call or a shell job
      only the processes below the harness count; for a subagent or a web
      search the harness's own traffic too. A chat in its harness's own
      screen shows `a command · cpu 340%`, without the name.
    - Cost, measured with 15 chats open: the sidebar and its children take
      about 7% of one core while any chat works, however many do, and 3%
      while none does. Most of it is `ss`, 4 times a second.
   Decided (2026-12-25, nitty 148): a chat whose turn ended while its
   background jobs still run is not waiting for the user: it shows as
   running in the background, with the job's name and a live elapsed
   time, and stays in Recent chats. It waits for the user when no job is
   left; an ask still comes first. The user can write in it meanwhile.
3. Decided (2026-12-23, nitty 63): no box with the selected chat's prompt
   across the top: it repeated the right pane and moved everything below
   it. The right pane shows a cut prompt only on
   the line of a folded chat (The composer, point 12); the short
   title is for the left pane only.
4. One key, `n`, new prompt. The user writes
   the whole prompt; n8s puts it in the closest topic or opens a new one,
   and the status line says where (`42 → # n8s`).
   Decided (2026-12-23, nitty 44): the prompt is written in the right
   pane, never in the sidebar. With no chat shown, the right pane is the
   new prompt and has the keyboard; `n` shows it
   there and moves the keyboard to it (`src/ui/compose.rs`). Proposed (built
   this way, not confirmed): esc goes back to the selected chat; the
   unsent text is kept in `.nanonities/draft`; alt+enter is a new line.
   Any full-screen pane waits at most 100 ms for a key, then draws again:
   crossterm misses a resize that comes before its first poll.
5. No reply key: to go deeper the user writes in the chat's session, and
   subject shift makes the reply when needed.
6. A wrong guess is fixed with a key: one moves a chat to another topic,
   one renames a topic.
7. (Done: "channel" became "topic" in commands and folders; see
   `HISTORY.md`.)
8. Decided (2026-12-24, nitties 113 and 114): the left pane
   holds only conversations, at full height, still 30 columns. No list
   by topic: 18 of 20 topics held one top-level chat. Topics stay
   underneath, since they decide which shared `AGENTS.md` a chat reads.
    - Each conversation has two lines, mark and title, then its state in
      grey, and a blank line after it:

      ```
      ◆ Recent chats layout
        asks: which view first?
      ● Fix the flaky test
        running · 3 min
        ● Try it without tmux
          running · 1 min
      ✓ Status on lower edge
        finished · 14:52
      ```
    - `◆` only when the last reply ends with a question
      (`classify::ends_asking`) or the chat asks inside a turn; `✓`, dim,
      when the turn ended without one. `!` and `●` stay as they are.
    - Order: the chat the user wrote in last is on top; activity changes
      only the mark and the second line.
    - Conversations are not indented under each other (nitty 138):
      each row is a whole path (Subject shift, "The tree", c).
    - Decided (nitties 118 and 119): two sections. **Recent chats** holds
      what is running, asks, or waits for the user; below it, **Closed
      chats** holds finished, stopped and closed chats. The state
      the row shows decides. Nothing is closed by moving down: a line
      written in it brings it back up.
      Decided (nitties 122 and 138): a conversation's
      row takes its state from its latest chat; an older one decides it only
      in the middle of a turn (`!`, `●`), never with a question its last
      turn ended with. A chat resumed without a message whose process
      is gone is stopped, not "waiting for you".
      Changed (2026-12-25, nitty 184; built in nitties 187 and 193,
      `src/app/finished.rs`): a finished chat (`✓`)
      does not drop to Closed chats at once.
       - It stays at the very end of Recent chats, below what runs, asks or
         waits; the last one to finish is at the bottom.
       - It moves to Closed chats after 1 hour (a setting) of the user's
         activity in other chats, or when n8s is started again. A minute
         counts when the user wrote or pressed a key in n8s in the last 5
         minutes (a starting value), so lunch does not count. Opening the
         chat or writing in it resets its clock.
       - One not opened since its answer never moves by itself; on screen
         when it finished counts as opened.
       - Moving closes nothing. `x` still closes at once. The end of its
         idle process does not move it: it stays `✓ finished`. A chat
         stopped in the middle of a turn goes to Closed chats at once.
       - As built, not discussed: the settings are `[finished] after` (60
         minutes; 0: only a start moves it) and `away` (5). "Started again"
         is `n8s` run while no other terminal shows it. Once moved, a chat
         comes back up only with a new answer, not when opened. What was
         finished before the first run with this rule is in Closed chats.
      Decided (2026-12-26, nitty 251; built and merged in nitties
      252 and 253). It replaces "at the
      very end of Recent chats" above and "one row per path" (Subject
      shift, "The tree", c) for the left pane:
       - A chat whose last answer ends with a question moves to Closed
         chats by the same rule as a finished one: after the hour of
         activity, or when n8s is started again. It keeps its `asks:` line
         there; a line written in it brings it back.
       - Both also move 8 real hours (a starting value) after they were
         last on screen, time with n8s closed included.
       - Never moved: a chat that runs, one that waits in the middle of a
         turn (permission, question), one not opened since its answer.
       - Order: what runs or waits in the middle of a turn first; then all
         the rest by its latest message, the newest on top.
       - Recent chats is the live part of the map, drawn downwards: where a
         chat has two or more children, its title is a heading with
         `1 of 4 done · 1 asks` under it, and the children are branches
         (`├─`, `└─`). A click on the heading opens the parent's own
         conversation. A chat with one child stays one row, not indented.
       - At most 2 levels of indentation; deeper splits stay at the second.
       - A tree is in Recent chats while any of its chats is due there, and
         moves as one; finished chats stay beside their siblings. Older
         closed branches fold into `‹ 3 closed`, a click opens them. Its
         most urgent chat, then its latest message, gives its place.
       - The map above the conversation (UI point 21) stays as it is.
       - Decided (2026-12-26, nitty 253; built): in Recent chats a finished
         or stopped branch folds too, once none of its chats is due there
         any more, so a big old tree stays short. It changes "finished chats
         stay beside their siblings" above.
       - As built, not discussed:
          - In Closed chats only branches with all chats closed fold, whatever
            their age: the others keep their `asks:` line in sight.
          - The setting is `[finished] hours` (8; 0: never by the clock).
          - Questions from before this rule count as seen when they ended,
            so the old ones move at the upgrade, also one never opened.
          - A chat resumed without a message leaves Recent chats when its
            process ends, also if it had asked.
          - "Latest message" is the user's line or the answer that ended a
            turn.
          - The heading counts the conversations under it at any depth,
            folded ones too. Done is closed, `✓` or `↩`; asks is `!` or `◆`,
            so not a question whose process ended (`◌`).
          - A heading has a mark only if its own chat is mid-turn, or was
            written in again after the split.
          - A chat written in again that has one child: two rows, one after
            the other, not indented.
          - A branch is one line; a second one only for what asks or has
            background jobs.
          - `↵`, `→` or a click toggles a fold; `x` on it closes nothing. It
            is open while the cursor's chat is in it.
      As built, not discussed: a proposal is in Recent chats. Each section
      has the order above. A section without chats has no heading.
    - Proposed: the list has no limit of 7; it scrolls.
    - As built, not discussed: a row shows the most urgent
      mark of its latest chat and the older ones in the middle of a turn
      (`!`, `●`, `◆`, `✓`, then the rest), and the second
      line is of the chat that has it. An ended process keeps `◌`, a return
      `↩`; the second line still says what it asked, or when it finished
      (local time, a date when not today). The timeline's folded lines use
      the same marks. An older chat of a conversation has no row: `/` finds
      it.
    - Later, not approved for building: a big view of the same list over the
      whole window, on a key. The map of which chat came from which is a
      band above the conversation instead (UI point 21).

Keys: `m` moves the selected chat (by topic name or number, empty for a
new topic; a reply stays with its chat), `t` renames its topic. The
sidebar writes the selected id to `.nanonities/selected`. "You wrote" is
the file `wrote` in the nitty's folder; "waiting for you" is the mark `◆`
or `✓` (point 8), the file `waiting`, set by claude's `Stop` hook and pi's
`agent_end`. A permission prompt or a question inside a turn, on claude's
own screen, shows `◆` too: claude's `PermissionRequest`
hook runs `n8s claude-ask`, which writes the file `asking`; no hook tells
that it was answered, so the sidebar reads the pane until claude's input
box is back. `asking` is not `waiting`: the turn still runs, so `x` still
asks twice and idle never ends it.

Proposed (built this way, not confirmed): `x` closes a top-level chat.

## Subject shift

Decided:

1. A command decides whether a message opens a new subject, and where the
   new nitty goes (point 8 and "The tree"), so that the flow feels natural.
   The user confirms or overrides with one key.
2. It uses a local embedding, never an LLM (2026-12-25, nitty 170; open
   point 8).
3. Decided (2026-12-22): the cut itself is The slice. The first
   classifier, `minishlab/blink-8M`, was counted and could not tell a new
   subject from the same one.
   Decided (2026-12-27, nitties 287 and 288; built in nitties 289 to 295):
   the similarity check stays and is improved:
   a. The model is chosen by a test on this project's real cuts, not by
      public rankings: `blink-8M`, `bge-small-en-v1.5`, `EmbeddingGemma`,
      `Qwen3-Embedding-0.6B` (the expected winner) and `4B`. The best one
      under about 0.3 s per check is the default; a larger one can be a
      setting. Still local, never an LLM that writes text.
   b. The model stays loaded in one background process, which the hooks
      ask, and the vectors of old lines are saved.
   c. Staying is the default: a line leaves its conversation only if it
      is unlike it and closer to another chat by a margin, or unlike
      everything with a very low score.
   d. Short lines, answers to the last reply and lines that point back to
      it stay without a score.
   e. A line is scored against each earlier line and each line of the
      last reply; the best match counts, never one joined text.
   f. Target: at most 5% of real follow-ups separated, then as many new
      subjects caught as possible. The bars are measured again.
   Result, on 347 lines of this project (284 follow-ups, 63 new subjects).
   Bars chosen on 4/5 and counted on the rest: caught / wrongly separated,
   median time of a text, memory:
   - blink-8M 15% / 1.9%, under 1 ms, 77 MB
   - bge-small 44% / 3.0%, 15 ms, 270 MB
   - EmbeddingGemma Q8 44% / 2.5%, 67 ms, 1.5 GB
   - Qwen3 0.6B Q8 51% / 3.1%, 85 ms, 1.2 GB
   - Qwen3 0.6B Q8 on the first 300 characters 54% / 3.8%, 51 ms, 1.2 GB:
     chosen
   - Qwen3 4B Q4 37% / 2.8%, about 3.8 GB, not timed on the CPU
   As built, not discussed: the process is one for all projects, starts by
   itself, ends after 10 idle minutes and downloads the model (640 MB) in the
   background. A line waits for it at most 2 s; without a score it stays. A
   line alone takes about 150 ms (p95 about 0.3 s). `N8S_SIMILARITY=off`
   turns it off.
   Decided (2026-12-27, nitty 297): the check stays before the line is sent,
   never "a child at once, moved later": a move changes the tree, not what a
   session knows, and most lines are follow-ups. Built
   (`embedding::preload`): the model loads in the background when n8s opens
   and when the user types in n8s's own prompts, asked at most once a minute.
   Changed (2026-12-28, nitty 324) for a line whose score does not come in
   2 s: it goes into the current chat at once, is scored in the background,
   for minutes if need be, and moves to a chat of its own when it is a new
   subject. A line with a score in time is still judged before it is sent.
   Built (`src/app/late_line.rs`). As built, not discussed:
   - All that was written after the line moves with it. A turn that still
     runs is stopped; the new chat is told what the old one replied, and not
     to do it twice; the old chat is told at its next line that it moved.
   - `Alt+Shift+s` keeps it, for 5 s before the move. The new chat is shown
     only if the old one is, and no key was pressed for 3 s.
   - After an hour without a score the line stays. A late line is not split,
     and one in a chat over budget is handed off as before.
   Lines kept with `Alt+Shift+s` and chats moved by hand are saved in
   `.nanonities/similarity.jsonl`, as cases for the next test.
4. Decided (2026-12-22): an unsure score offers the cut. No model is
   called to break the tie. A wrong cut is one key to refuse; a missed
   cut is the long session.
5. Changed (2026-12-27, point 3 e): the line is compared to every user line
   and title of its conversation, and to each line of the last reply; the
   best match counts. The conversation is the chat, those above it, and those
   they were typed in. Not to tool output, nor to older replies.
6. Decided (2026-12-22): a short line (under 4 words) is not classified. All
   of these are configuration. Bars, proposed, not confirmed by the user
   (nitty 294): a line leaves when its best match at home is under
   `[shift] same_above` (0.57) and another chat's is higher by
   `other_margin` (0.08), or when home is under `unlike_below` (0.35).
   Measured with the built code on the lines of point 3: 29 of 63 new
   subjects caught, 6 of 284 follow-ups wrongly separated (2.1%), 5 of the
   105 that were once cut (4.8%). The bars were chosen on the same lines.
   `place_above` is 0.71 (7% of lines from other projects still find a
   parent); `join_above` is 0.66 (4%).
7. Built for pi and claude: see open point 10.
8. Placement follows meaning (2026-12-22, nitties 14 and 28;
   `shift::placement`). The new nitty goes under the most similar nitty
   anywhere in the tree, never by where the user was typing. It is always
   a new child of that nitty, so a sibling of its other children, with its
   own session, seeded as "The tree", d, says; the match
   changes where it sits, never what any session holds. Every
   nitty is scored (closed and proposed ones too) by title and seed; a
   tie goes to the deeper, then the newer one; below `[shift] place_above`
   (0.71, point 6) for all, the new nitty is a top-level chat. Without the
   model it stays under the current nitty. The one key means
   stay, not a choice of parent.
   Changed (2026-12-26, nitties 268 and 269): the conversation typed in
   is tried first ("The tree", b).
   Decided (2026-12-27, nitty 275): chats are linked by fixed rules and the
   local model, never by an LLM, also not by a chat that found its origin
   with `n8s find`. Same input, same place, however busy the computer is.
   Built (nitties 309 and 314):
   - The model's libraries are optimised in the debug build too
     (`Cargo.toml`, `profile.dev.package."*"`): there a text took 8 to 21 s,
     so no line of this project had a score in time. Now the median is about
     0.5 s, on a busy computer (load 12 to 17); not measured on an idle one.
     In a burst of load one text still took 8.5 s: the next point is for that.
   - The similarity process ends when its binary is replaced (nitty 321).
     Before, a busy one was never idle, so one from
     before that optimisation ran on for a day, at 20 s a text, and no new
     subject was found. `publish.sh` builds in `target/publish`: the test
     build of the crate `n8s` has no optimised libraries, and had replaced
     `target/debug/n8s`.
   - A missing score is never final: the line is not held up, and its place
     is checked again when the score arrives. A new chat placed without all
     its scores keeps `late-place` in its folder until then
     (`src/app/late.rs`), and is placed by the rule for a new line. A line
     sent into an existing chat has that chat checked by regrouping, and
     itself moves (point 3, nitty 324) when it is a new subject.
   - A waiting line holds back regrouping for its own chat only. Chat 67,
     waiting since 2026-12-23, had stopped it for the whole project.
   Of the same decision:
   - Measured and left out (2026-12-27, nitty 310): a second rule for lines
     that say too little ("I did not understand the answer to gui?"): a rare
     word of the line in another chat's title, with a reply opened recently
     there, lowers the score needed. As first described, 32% or more of its
     links were wrong. The best of 22,400 settings that link that line to
     its chat had 12 right and 0 wrong on the lines it was chosen on, but
     settings chosen on 4/5 of the lines were 32% wrong on the rest (limit
     5%). `opened` was not known for past lines: the last line written in a
     chat stood for it. Scripts: `.nanonities/similarity/rule310/`.
9. Decided (2026-12-22): the confirm is an Alt+Shift key, not a dialog
   inside the harness. The withheld line waits one second. Doing
   nothing opens the child. `Alt+Shift+s` sends the line back into the
   session it was withheld from. The sidebar shows the context fraction
   a pi turn reports, and does not cut on that fraction.
10. Decided (2026-12-22): a session's first line is never judged. It is
   the seed with its `[nanonities]` header and belongs to its own nitty;
   judged, it would be cut again (`shift::judge`, shared by both hooks).
11. Decided (2026-12-22, nitty 18): a closing request is never judged: it
   has no subject of its own (`classify::is_closing`). That is the handoff
   prompt n8s types, a line of at
   most 8 words holding `return`, `close`, `closing` or `done`, or a line
   holding both `write` and `return` at any length. The word
   list and the length are starting values, not a measurement.
12. Decided (2026-12-22, nitties 29 and 30): a line holding several
   subjects is split automatically, as a whole line is cut: no proposal.
   It is split only at boundaries the user marked (numbered points,
   paragraphs), never inside a sentence. Each new part's seed holds the
   whole line with its own part marked. The parts wait one second;
   `Alt+Shift+s` refuses the split and sends the whole line to the
   current session.
   As built (`src/domain/split.rs`, `shift::commit_split`): the parts
   are the numbered points (1, 2, 3 in order) or else the paragraphs; a
   paste, an answer to the last reply, a closing request and a first
   line (a seed, when its session gets it)
   are never split; a short part joins its neighbour. Proposed: a
   part is new only under `[shift] split_below` (0.35; 0
   turns the split off) for the session's subject and for every part
   that stays; new parts alike share a chat; the parts that stay are
   typed into the session, which stays shown; without any, the first new
   chat is shown; a split wins over the budget cut. 2% of
   neighbouring lines of one chat are under 0.35, and 26% of the lines of two
   chats.
   A new prompt is split too (`shift::new_prompt`,
   from the new prompt and from the headless input): each subject opens a top-level chat, the first is shown. It
   waits its second in `.nanonities/new-split`; `Alt+Shift+s` keeps one
   chat.
13. Decided (2026-12-22, nitties 29 and 30): the line is also compared
   to the session's last reply (only the last one; point 5 still
   excludes the rest of the transcript and tool output). An answer skips
   the score and is never cut as a new subject; the budget cut still
   applies. claude reads the reply from the
   transcript, pi's hook sends it as `reply`. A line is an answer when:
   - one of its standalone whole numbers (not `0.55`, `1.2.3`, `v2`) is a
     numbered point of the reply, a line that starts an ordered item
     (`4.`, `4)`, also bold, heading or bullet; `classify::is_answer`);
   - it opens with a yes or no (`y`, `yes`,
     `no`, `I agree`, `I confirm`; not `ok`, which often only
     acknowledges) and the reply asked a question (`classify::is_yes_no`);
   - it points back to the reply: it quotes it, says "you said" or the like,
     or opens with a word that needs what was before, as "and"
     (`classify::points_back`).
   Changed (2026-12-27, point 3 d and e): likeness to a line of the reply is
   no longer an answer by itself (`answer_above` is gone); those lines count
   as part of the conversation (point 5).
14. Decided (2026-12-22, nitties 29 and 30): placement has no toggles.
   The one key means stay or not, never where. A
   wrong place is fixed later by a move command; a move changes no
   session.
   As built (`src/app/moves.rs`): `n8s move <id> [<parent>]`, with
   its replies; without a parent it becomes a top-level chat in the
   topic it was in. In the sidebar, `m` then `>42` puts a chat or reply
   under chat 42; empty takes a reply to the top level. The folder is
   renamed and a link stays at its old path, since a session was told
   absolute paths: what it writes there still arrives. The store skips
   links. Proposed: links are never cleaned up.
15. Decided (2026-12-24, nitty 104): over the budget, a line
   is the same subject only from a bar of its own, `[shift]
   same_above_over_budget` (0.58 with the new model, whatever the other
   chats score: 34 of 63 caught, 24 of 284 wrong). The
   session is left anyway, so a wrong cut costs little: only the handoff.
   The answer rules (point 13) stay as they are.

Rejected (2026-12-22, nitty 28):

3. A line never goes into another nitty's session: no jump, no merge,
   not even offered. Move forward, never revive an old context; a
   similar nitty only decides where the new one is placed (point 8).

Earlier draft:

4. (Built: the hooks of open point 10; see `HISTORY.md`.)
5. (Now point 3.)
6. Optional: the session's own model may propose up to 3 nitties when it
   sees a fork. Off by default, switched on per project.
7. (Now point 6.)

### Regrouping (decided 2026-12-27, nitty 302; built in nitties 303 to 305)

Replaces "Nothing regroups by itself". n8s checks in the background, all
the time, whether each chat still sits in its best place. A move changes
only the place in the list, never what a chat knows.

1. When: only when the answer could have changed: a chat got new lines, a
   new chat could be a better home for existing ones, or the model or the
   bars changed (then every chat is checked, which also repairs the chats
   placed before the improved check).
2. Clear wins only: the new place must beat the current one by a margin,
   larger than the one for placing a new line, and measured on this
   project's real chats first.
3. Never moved: the chat the user is in, chats placed by hand, builds, and
   continuations of their parent. A chat whose move was undone stays put.
4. Calm list: moves wait until the user has stopped typing and navigating
   for a while, then happen together. One line says "3 chats regrouped",
   with a key that undoes them.

As built (`src/app/regroup.rs`). The values and rules below were chosen by
the agent that built it, not discussed with the maintainer:

- A chat is judged by its own lines, without answers, lines that point back
  and closing requests: the mean of each line's best match in a place. The
  new place needs `place_above` (0.71) and `[shift] regroup_margin` (0.10)
  over the current one. A top-level chat, or a move under a newer chat,
  needs 0.81. Under `unlike_below` with no better place, it goes to the top.
- Measured on this project (303 chats, 160 judged): 10 chats move at 0.10,
  9 rightly by the agent's judgement (301 under 100 is wrong); 14 at 0.08,
  8 at 0.15. The first pass takes 87 s without saved vectors, later ones
  about 1 s, so any change checks all chats.
- Moves wait for 60 s without a key (a proposal, not measured) and for an
  attached terminal. Chats with a pane, and the one shown, stay.
- `alt+u` (`undo`) puts the last moves back, and those chats stay for good.
  A chat never goes back by itself to a parent it left, and a top-level one
  never goes under a newer one, so the moves come to an end.
- A chat moved to a topic by hand is pinned from now on; such moves made
  before this were recorded nowhere, so those chats are not protected.
- Scores that are not all there are asked for again after 10 s, and without
  a model after 10 minutes, unless similarity is turned off (nitty 309).
- State: `.nanonities/regroup.json`. In a chat's log: `regrouped: from`; by
  hand it is `moved: from`.
- Open: top-level chats do not change topic by themselves. At 0.10, 15 would.

### The tree (decided 2026-12-25, nitty 190; built)

Replaces whatever says otherwise, here and in The composer, point 18.

- a) The parent link is graphical: it never gives a chat context. A chat
  no longer reads its parents' `AGENTS.md`, only the root's and its
  topic's.
- b) Same topic: a child. A budget cut, a build and a continue are always
  children, without the embedding; for other cuts the embedding picks the
  chat whose topic the line continues. If that chat already has a child,
  the new one is its sibling. Similar to nothing: a top-level chat.
  Changed (2026-12-26, nitties 268 and 269; built in nitty 270): the
  conversation the line was typed in is tried first. On a match the new
  chat goes at the end of that path, under the chat it was typed in, even if
  it is more like an earlier one: a cut never makes a branch inside its own
  conversation. No match: the rule above. Sessions stay separate, as in a).
  Changed (2026-12-27, nitties 289 to 295): "match" is the rule of Subject
  shift, points 5 and 6; the bar of its own, `here_above`, is gone.
- c) The right pane shows the path from the top chat down to this one as
  one conversation; the parent's text is repeated above each sibling. It
  no longer follows `from`. The cuts inside a path are not shown.
  Decided (nitty 202): the map (UI point 21) draws the same tree, by
  parent, not by `from`. Recent chats has one row for each such path, so
  each sibling has its own row; a chat with one child shares its row.
  Changed (nitty 251): siblings are branches under their parent's heading
  (UI, Recent chats).
  Decided (2026-12-26, nitties 268 and 269; built in nitty 270): a row takes
  the title of its first chat, not of its latest; its mark and second
  line still come from the latest. A heading and its branches keep their
  own titles; as built, a branch of several chats has its own first one's.
- d) The seed names both chats: the one it is shown under and the one the
  line was typed in.
- e) `n8s find "<words>"`, without an LLM, searches the conversations: the
  chats shown above, the one typed in, the topic, then the rest. At most
  5 short passages, each with chat id and title; words and embedding
  together. The agent calls it, before asking, when a line refers to
  something it does not have. One clear match: it uses it and names the
  chat; several: it lists them numbered and the user picks; none: it asks.
- As built, not discussed (starting values, tried on this project's chats):
  - A passage without the words counts from a similarity of 0.68
    (new model; about 5 to 7% of unrelated ones reach it).
    Similar passages under 6 words are left out.
  - Passages found by similarity come most alike first, whatever the chat.
    Within a chat: the passage with most words, then the latest. At most 2
    per chat, and the same excerpt once.
  - It takes 0.3 to 0.4 s on about 2,700 passages, 0.7 s the first time.
  - `n8s find` has no special permission: where commands ask, it asks until
    the user approves it for good once (alt+g).

## The LLM boundary (earlier draft, reopened)

The first draft said nanonities never calls a model and holds no key; the
only LLM is the one the harness runs inside a session. Decided subject-shift
point 2 reopened this; settled since without an LLM (open point 8).

| Inside a session (LLM) | Outside (deterministic, nanonities) |
|---|---|
| judging that the work is done | the tree, the nitty files, their states |
| writing a return, only when asked or before a build (Closing 10-13) | writing every other return, from the transcript; starting, resuming, ending harness processes |
| optional: proposing nitties it notices (off by default) | hooks: reading the input, writing files |
| | the subject-shift check (embedding: open point 8) |
| | the context meter, read from the transcript's usage |
| | the fixed instructions given to every session |
| | editing a seed by hand, creating a nitty by hand, export |

- Decided (2026-12-23, nitty 48): closing calls no model; n8s collects
  the return (Closing point 10).

## Closing

Decided:

1. Closing removes nothing: the story is kept. A closed chat is greyed and
   listed under Closed chats (Chats and topics, point 8). There is no
   separate archive view.
2. A nitty is a terminal with a prompt that is always there. Writing in
   a closed nitty reopens it. Writing in an open one continues the
   current slice, not the same session for as long as you type (The
   slice, 2026-12-22).
3. (Replaced by points 10 and 11: x used to send a closing prompt, and
   the session wrote its return as a turn.)
4. (Replaced by point 11: x twice used to close without a return.)

Proposed:
5. (Replaced by point 11.)
6. x is a sidebar key; inside the terminal, keys belong to the harness.
   A slash command (`/close`) can do the same from inside.
7. Behind every trigger, one deterministic step, `n8s close <id>`: store
   the return, set `closed`, end the process through the adapter
   (the rule is in open point 7), release the lock. Only the user's key
   ends a process; a session never ends itself. Changed by point 12: the
   user's yes to a build counts as that key.
8. Decided (2026-12-21): when the session writes a return (point 10), it
   writes it to the nitty's `return.md` with its normal write tool: no shell needed. A session cannot read an
   environment variable without a shell, and the fixed instructions are
   the same for every nitty, so the path is given in the header of the
   first message (open point 14). Since nitty 154 they are the same for
   every nitty of a kind (point 14).
   `N8S_NITTY` and `N8S_RETURN` are still set, for hooks.
9. When a nitty's process has ended (idle, reboot, closed), its pane
   still shows the last screen and a prompt; writing there resumes the
   session with the message (UI point 2 above).

Decided (2026-12-23, nitties 48, 52 and 56):

10. Closing calls no model. n8s writes `return.md` from the session's
    transcript (`src/app/closing.rs`): the title and first prompt, the files
    written or edited, the last reply word for word, the transcript's
    path. A return the session wrote is kept instead; it writes one only
    when the user asks ("write the return") or for point 12. Limits:
    files changed by shell commands are not listed, and a chat whose
    transcript cannot be found gets only its title and prompt.
11. x closes at once. If a turn is running, x asks for a second press,
    since closing cuts the turn. It also closes a chat whose process has
    ended.
12. A brainstorm that settled something ends with one question that names
    what will be built ("Shall I build it: ...?"), never "may I close?".
    On the user's yes the session writes its return with a last section,
    `## Next`, the seed of the build. When that turn ends, n8s closes the
    chat and starts the build in a reply under it, with no key. An answer
    that changes something just goes on with the brainstorm.
13. A small edit is built in the same chat after the same question. With
    nothing left to build, the agent says it is finished and asks
    nothing; the chat stays open until x.
    Decided (2026-12-26, nitty 240; built on the branch
    `w-several-builds`, merged): independent subjects are built in as
    many sessions, by default and in every project, to keep each context
    small. The return has one `## Next` for each, and n8s starts them all
    at once, each in a reply.

Decided (2026-12-25, nitty 153; built in nitty 154, merged
into main):

14. Every chat has a kind, which selects the instructions it gets. n8s
    ships two, `talk` and `task`. A chat the user starts is `talk`; one
    started from `## Next` is `task`, or the kind that a line
    `Kind: <name>` in `## Next` names. A relay keeps the kind. An unknown
    kind falls back to `task`. No model call chooses it.
15. Three layers: rules true in any project are in the binary; a
    project's own are in `nanonities/kinds/<kind>.md`, tracked by git and
    optional; the task itself is in the seed. A project adds a kind by
    adding a file. A kind other than `talk` and `task` gets `task.md`
    plus its own file. Without any file, n8s works as shipped.
16. A chat that is not `talk` gets the topic's file as a list of sections
    with line numbers, not as a file to read whole; `## Next` names the
    sections it needs. The notice watches the kind files the chat was
    given.
17. A `talk` chat asked for work directly does it there, and reads the
    project's `task.md` first when it exists.
18. n8s never rewrites a project's root `AGENTS.md`. This project's own
    root is split: it keeps what every chat needs, the rest goes to
    `nanonities/kinds/talk.md` and `nanonities/kinds/task.md`.

Decided (2026-12-25, nitty 238): the keep-reads-small rule is one of
point 15's rules true in any project. It is written once, in
`src/domain/protocol.md`; the talk and task protocols do not repeat it.
n8s does not scan another project's `AGENTS.md`, and does not suggest
adding or cleaning lines there. The text names no tools; when a read is
too large, the read guard names the knobs (The slice, point 9).
Built (nitty 238, `src/domain/protocol.md`), merged.

## Contributions

Users of n8s suggest improvements to n8s itself, as an issue or a pull
request on its repository. Decided (2026-12-25, nitty 156). Issues are
built (nitty 160, `src/app/feedback.rs`); pull requests (points 5 and 6, and the parts about code in 2 and 4)
are not built yet:

1. A setting, off by default. The user enables it after a short privacy
   notice. It lives in the user's own n8s configuration, never in a
   project's files: a cloned project could otherwise turn it on.
2. A preview, as an `.md` file, shows all that will be published: the
   exact title and body, the target repository, the account, the branch,
   the commits with author and email, and the full diff. An issue has the
   same preview without the parts about code.
3. The setting only allows n8s to offer. Each issue or pull request needs
   its own yes.
4. n8s sends it, not the agent, which only writes the draft. On the yes,
   n8s pushes to the user's fork and opens the pull request from exactly
   what was shown; if anything changed since, it asks again. This guards
   against an agent tricked by text it read. Limit: an agent with free
   shell access could still run `gh` itself.
5. The work happens in a separate clone of n8s, and its chat gets only the
   suggestion, not the conversation it came from.
6. Issues are built first. Pull requests come later, with developer mode:
   the clone, its build, and the way back to the released binary.
7. An agent offers at most once per chat, and only when the user complains
   about n8s or suggests an improvement to it. A command, such as
   `/feedback`, always works.
8. Issues: the setting is `contributions` in the user's configuration;
   n8s ignores it in a project's. While it is off, chats get no
   instructions about it, and `/feedback <text>` first shows the privacy
   notice and asks whether to enable it. The draft holds only the
   suggestion, the n8s version, the OS and the harness: no code, paths or
   project names. The user can send, edit or cancel it. n8s sends with
   `gh` if the user is logged in, else opens a prefilled GitHub page in
   the browser.

As built (chosen by the agent, not discussed): the preview is a tmux popup
on `feedback.md` in the chat's folder (`.nanonities/` for a new prompt);
alt+y sends, alt+e edits, esc cancels and keeps the draft. An agent's draft
comes up by itself when its turn ends, and again only if it changed.
`/feedback` alone opens the draft that is there. Limit: in claude's own
screen `/feedback` is claude's command, and n8s cannot catch it: its hook
does not run. n8s's input, the new prompt and pi's own screen take it.

## UI

Decided:

1. The layout follows Slack, which experts studied deeply, rather than a
   drawn tree, which would make the product hard to use: a sidebar and a
   main area. The sidebar's lists are in Chats and topics. The project is
   the workspace.
2. No depth limit (decided 2026-12-22, nitty 15; it replaces "at most
   three levels"). The mental load is kept low by the view instead: the
   expanded thread moves flush left with a breadcrumb (composer point
   3), and placement by meaning keeps the tree shallow (Subject shift
   point 8). A top-level nitty is a chat; every
   nitty below it is a reply.
3. A nitty appears in exactly one place. Every other view (activity,
   search, recent) only links to that place and never opens a copy; a
   running session is never opened twice.
4. An overview of all topics, to switch between them easily, is very
   important.
5. No separate "swap" feature: clicking a nitty in the sidebar shows its
   terminal in the main area, and the other sessions keep running.
6. (Dropped: handing the whole screen to one harness; see `HISTORY.md`.)

Proposed:

7. (Dropped, 2026-12-25, nitty 170: no Activity view; open point 12.)
8. Decided (2026-12-25, nitty 170): tmux. n8s runs as the sidebar in a left
   pane, each session lives in its own pane, and sessions survive closing
   the terminal window (tmux detaches). Cost: tmux is a dependency (open
   point 11).
9. n8s knows which nitties have a live process and focuses the existing
   pane instead of resuming a second time. Decided (2026-12-21): liveness
   comes from tmux, not from pid files (Milestones, point 4).

Earlier draft:

10. Rust: one binary with nothing to install; ratatui for the terminal
    UI.
11. A graphical mind map, if wanted, comes later as a read-only export
    (markmap). Extending a mind-map app (Freeplane, h-m-m) was set aside:
    it gives the drawing, not the hard part, which is running and closing
    sessions. XMind is not open source.

Decided (2026-12-21):

12. `n8s` alone opens the workspace, as `slack` opens Slack: the sidebar
    on the left, the main area on the right, starting empty (The
    composer, point 20), the sessions running underneath. It creates the
    project's tmux session or joins it if it exists; closing the terminal
    detaches.
13. First run: `n8s` in a project without `.nanonities/` creates it and
    shows an empty prompt; what the user types becomes the first chat
    and starts its session (UI point 1). No `init` or `new` by hand.
14. The commands (`open`, `close`, `continue`, ...) stay as the layer the
    sidebar calls and for scripts; the user does not need to type them.

Decided (2026-12-22), the status bar:

15. One line at the bottom of the main area, drawn with tmux's pane
    border (`pane-border-status bottom`). Left: the shown nitty's stats, kept in a pane option, so they
    move with the pane on `swap-pane`. Right: the global stats. The
    sidebar writes these options on its one-second reread; no extra
    process.
    15a. Decided (2026-12-24, nitty 109): the key bar, tmux's status line,
    one row under both
    panes. It shows the shared keys, after the sidebar's own while the
    sidebar has the keyboard. The panes show only the keys of what is
    typed in them (`↵ send`, `esc cancel`). The numbers stay on the border.
16. The shown nitty's stats: harness and model, context size
    (`53k / 200k (27%)`), turns, the session's cache-read tokens (the
    cost, see Why), and how long it has run or been idle.
17. Where the numbers come from. claude: the `usage` of each assistant
    message in the transcript. The context is `input + cache_creation
    + cache_read` of the last one; the cost is the sum of `cache_read`.
    The window comes from the model name: 200k, or 1M for `[1m]`. pi:
    `pi-shift.ts` also writes tokens and window from
    `getContextUsage()`.
18. The global stats on the bar: live processes against open nitties
    (`● 3 live / 7 open`), context tokens held by live sessions, and
    cache-read tokens today, and the live sessions' memory (PSS,
    nitty 58). Chats waiting for you (`◆ 2 waiting`, left out when none;
    built in nitty 62).
19. The sidebar's foot shows the average turns and peak context over all
    nitties, and a sparkline of cache reads per day. Proposed: a
    sparkline of the context at each turn.
20. All of this is built (`src/ui/stats.rs`): the pane options `@n8s_stats`
    and `@n8s_global`. pi's hook writes JSON (tokens,
    window, percent, turns, model, curve) to the nitty's `usage` file.

Decided (2026-12-24, nitties 123 and 125), the map:

21. A band of at most 12 rows above the conversation shows the tree, by
    parent (Subject shift, "The tree", c; built), as lanes from left to
    right (`src/ui/map.rs`).
    `alt+shift+m`, from either pane, shows or hides it, and so does a
    click on the switch at the right
    end of the left pane's first heading (`map ○─`, `map ─●`).
    As built, not discussed: no ids, a click opens a chat, the wheel
    scrolls. `home.rs` draws it, not a tmux pane, so it is not there with
    `headless` off or on a harness's own screen. It shows all chats but
    proposals, also those a start hides. The first chat that came out of
    another continues its lane, the others drop below; a long lane keeps
    its newest end after `‹ N earlier`. A closed chat has a dim title and
    no mark. A window under 30 rows does not show it. On or off is the
    file `.nanonities/map`, off at first, the only state: both panes read
    it. The switch scrolls away with its heading.

Decided (2026-12-25, nitties 179 and 180; built in nitty 181),
the statistics box:

22. A click anywhere on the sidebar's foot opens it in the map's band, a
    second click closes it. The band shows the map or the statistics, never
    both; closing the statistics brings the map back if it was on. Size,
    wheel and limits as for the map (point 21); when it cannot show, the
    status line says so.
23. On top, about 8 of the 12 rows: a bar graph with a scale on the left
    and times below. Two switches, by click: `hours` (last 24) or `days`
    (last 30, the default); `cache reads` (the default), `context` (average
    tokens per request) or `messages` (the user's). Empty hours and days
    stay as gaps. One line under it explains it, with the total or average
    and the highest point. Only claude chats have the data; the box says so.
24. Below, by scrolling, each with a dim explanation: turns per chat and
    peak context (average, median, highest with its chat), cache reads
    (today, 7 days, all), the chats with the most cache reads (a click
    opens the chat). No llm calls.
25. The foot's label becomes `per chat: 1.4 turns · peak 80k`, one decimal.
    Its small graph keeps empty days too. Hours and days are local time
    in the box and in the foot, no longer UTC.
    As built, not discussed: open or not is the file `.nanonities/stats`;
    the map's switch or key takes the band back from the statistics; "cache
    today" on the bar is local too; the switches are not kept between
    starts; a click on one scrolls back to the graph.
    Decided (2026-12-27, nitty 307; built): the
    foot is gone, and its label with it (the box has the numbers). Its small
    graph is on the first heading, between "RECENT CHATS" and the map's
    switch: the last days that fit, about 8 at the usual width, up to 30.
    A click on it opens and closes the box; it is cyan while the box is
    open. It scrolls away with the heading, and a search hides it. This
    replaces "foot" in points 19, 22 and 25.

Decided (2026-12-25, nitties 183 and 185; built in nitties 189 to 223, merged
into main in nitty 223), navigation and shortcuts. It replaces the keys of
The composer, points 12, 14 and 15, and of M2 where they differ:

26. The input is home; the left pane is a picker. A key means the same in
    both panes, arrows go to what is seen above or below.
27. The rule: everything can be done with keys terminals pass through
    (`tab`, `esc`, `↵`, plain arrows, letters). `alt` and `ctrl` keys are
    only faster ways, so a conflict with a terminal never costs a function.
    Known conflicts: `alt+arrows` and `alt+shift+arrows` in Windows
    Terminal, `alt+1…9` in GNOME Terminal and Ghostty, `ctrl+k` in VS Code,
    every `alt` key on macOS until Option is set as Meta. `F1` is not used.
28. Moving: `tab` changes pane; `alt+↑/↓` the chat above or below;
    `alt+←/→` back and forward through the chats visited; `alt+w` the next
    chat waiting for the user; `ctrl+k` finds a chat, the recent ones with
    no text.
29. Left pane: `↑↓` preview, `↵` opens and goes to the input, `esc` returns
    to the chat and input the user came from; a second `esc` right after is
    ignored, so it cannot interrupt a turn. A typed letter filters the
    list and is never a command: `n x c m t q` and `j/k` are gone there.
30. Acting on a chat, from both panes: `ctrl+n` new, `alt+x` close, `alt+c`
    continue, `alt+h` harness, `alt+r` own screen, `alt+t` move to a topic,
    `alt+e` rename the topic, `alt+u` undo the last regrouping (nitty 305).
    `esc` also stays, while a line is being moved
    to a new chat. The answers (`alt+y`, `alt+n`, `alt+a`, `alt+1…9`) stay.
31. `?`, in the left pane or in an empty input, opens a menu of all
    actions, chosen with `↑↓` and `↵`, each with its shortcut. When a chat
    waits for an answer, its answers come first. A prompt starts with `?`
    only when pasted or after a space.
32. In an input of several lines `↑↓` move between the lines, otherwise
    they scroll the conversation. The key bar shows only the 5 or 6 keys
    useful at that moment, `? all keys` last.
33. The `alt+shift` keys keep working; on a harness's own screen only they
    and `focus_key` are n8s's, `tab`, `ctrl` and `alt` go to the harness.
34. Every shortcut can be changed in the configuration, as `focus_key`. No
    detection of the terminal and no set of keys per terminal: unreliable
    over ssh, and the keys would differ between machines.
    As built, not discussed: `[keys]` holds the keys of n8s's own panes,
    `[screen_keys]` the `alt+shift` ones; the names are in
    `src/domain/keys.rs`, `""` takes a key away, and a wrong or double key
    is refused by `n8s` with the reason. The statistics, `stay` and leaving
    n8s have no key, only the menu. A chat counts as visited (`alt+←`) after
    one second. After `alt+x` the right side is a new prompt, so `alt+c`
    right then says "no chat here".
35. The cold cache (decided 2026-12-27, nitty 274; built in nitties 276
    and 277).
    a) A chat's row shows a mark once its prompt cache has probably
    expired. b) Writing into a cold chat that holds a large context (50k
    tokens, a starting value) suggests continue instead of resuming. It
    only suggests: the line can still go to the same session.
    c) No keep-alive requests, for any harness: nothing is sent while the
    user is not writing. Measured on claude's transcripts: with the 1-hour
    lifetime, 1 of 2620 requests missed under an hour idle, 18 of 18 over
    it; those misses are about 4% of the input cost, and pinging every
    idle chat would cost more than it saves. grok has no documented
    lifetime and no way to extend it; most of its misses come within a
    minute, so not from idling.
    d) n8s leaves claude's cache lifetime at its default.
    As built, not discussed: the mark is a dim `❄` before the row's `%`, on
    closed chats too, not while a turn runs. Only claude's chats can be
    cold; pi's never count as such. For b) the line comes back into the
    input with "cold cache, 82k tokens: alt+c continue in a new chat · ↵
    send here" under it. `alt+c` closes the chat if it is open, without a
    model, and opens a child with the return and the line. The size is
    `[budget] cold`, 0 for no hint. A line judged a new subject opens its
    chat without the hint; the hint comes before the budget cut. There is
    none for a line typed in a harness's own screen, nor for a harness's
    commands.

Proposed: no dollar cost (prices differ by model and change); the
budget cut is settled in open point 13.

## Architecture

Decided:

1. nanonities does not build its own harness: it runs pi, claude and the
   others as they are, with their tools, permissions, models, logins and
   updates.

Proposed:

2. nanonities is a manager next to the harness: it holds the tree,
   starts and resumes harness processes, and installs hooks that call
   `n8s` from inside the harness. The Slack-like sidebar sits on top of
   it.
3. No proxy between the harness and the provider's API: fragile, and it
   breaks whenever a harness changes.

## Harness and LLM (earlier draft)

- Two separate settings, at four levels, each overriding the previous
  one key by key: global (`~/.config/nanonities/config.toml`), project
  (`.nanonities/config.toml`), nitty (its front matter), command line.
  Both can also be switched from the UI for the next session.
- First harness: **pi**; then claude, grok, cursor. One adapter per
  harness: how to start with a session id and the fixed instructions,
  how to resume, where the transcript is, how usage is read, how the
  hook is installed.
- An impossible pair is refused before launch: pi takes any
  `provider/id`; claude only Anthropic models; grok only xAI.
- codex (asked for by the user on 2026-12-27, nitty 308; how it works was
  chosen by the agent, not decided by the user). Checked against codex
  0.180.0 with a fake model; a real login and a real model were not tried.
  - Only OpenAI models. New chats go round pi, claude, codex with the
    harness key. At its limit codex offers claude; nothing offers codex
    unless `[fallback]` names it.
  - Headless is `codex app-server` (JSON-RPC, a line each). codex chooses the
    session's id itself: n8s stores it in place of its own when the session
    has started. So codex's own screen opens only for a chat that has had a
    turn.
  - Its hooks need the user's trust, so n8s uses none: the driver itself
    adds the notice about shared files as a second text of the user's line,
    and records codex's own edits. On codex's own screen neither happens.
  - A session that cannot start or resume ends with codex's reason, and the
    line is kept.
  - `/login codex` and `/logout codex` work from any chat (`/login pi xai`
    too). `/login codex --api-key` reads the key without showing it and
    gives it to codex by a pipe, the only way codex takes it.
  - `/model`, `/effort` and `/compact` go by the protocol; other commands
    need codex's own screen. A secret or a form is declined, and said.
- pi facts, checked in pi 1.9.1 (`pi --help`, `docs/extensions.md`):
  `--session-id` (finds or creates the session in the current folder),
  `--append-system-prompt <text|file>`, `--model provider/id`, `--name`,
  `--mode text|json|rpc`, `-e <extension>`, `-p`/`--print`
  (non-interactive: process the prompt and exit), `--no-session`
  (ephemeral). Extension events include `input` (can rewrite or handle
  the input before the LLM), `agent_end`, `turn_end`,
  `session_shutdown`; the context has `getContextUsage()`, `shutdown()`,
  `ui`; `pi.registerCommand`.
- claude facts, checked in `claude --help` and again on 2026-12-22
  against claude 2.1.355: `--session-id` (must be a UUID), `--resume`,
  `--name`, `--append-system-prompt`, `--model` (an alias or a full
  name), `--settings` (loads hooks), `-p` (print mode), and a positional
  prompt. `--system-prompt-snapshot` records the first request's system
  prompt and reuses it on resume until compaction, so a later launch's
  append is ignored. The protocol is the same text every time, so that
  is fine. Not yet checked: a positional prompt in interactive mode
  (the pi check is open point 16).
- Decided (2026-12-22): Claude models are reached through the `claude`
  CLI, as an optional harness, not through a login inside pi. pi stays
  available. A nitty is pinned to the harness it started on (open point
  15).
- Decided (2026-12-22): the default harness is the configured one, pi
  when unset. While a new nitty's message is being typed, `Alt+Shift+h`
  toggles between pi and claude. When the new prompt is not shown it opens
  on the other harness, from either pane. Enter starts on the harness
  shown. It does not change a nitty that already has a session.
- Decided (2026-12-22): a new nitty with a Claude model (`anthropic/...`,
  or a bare Claude id or alias such as `opus`) always runs on the claude
  CLI, whatever `harness` says. As built: toggling to pi leaves the
  configured Claude model out, so pi uses its own default model. A
  session already started keeps its harness (open point 15), and a
  Claude model is refused for one started on pi.
- Decided and built (2026-12-24, nitties 129 to 131): a claude chat
  starts without the claude.ai connectors, the `Skill` tool and the
  scheduling tools (`CronCreate`, `CronDelete`, `CronList`,
  `ScheduleWakeup`, `RemoteTrigger`): 18.7k tokens on the first request
  instead of 27.5k to 29.7k (claude 2.1.358; Skill alone is 7.2k).
  How: `disableClaudeAiConnectors` in the `--settings` file, and
  `--disallowedTools` with one comma-joined value, on start and resume.
  That flag is variadic, so another flag must follow it. A project's own
  MCP servers still load (`--strict-mcp-config` would drop them).
  Lost: claude no longer loads a skill by itself, and `/loop` and
  `/schedule` do not work; a skill typed as `/name` still loads.
  To restore, in any config layer: `[claude]` with `connectors = true`,
  or `without = [...]`, which replaces the list (`[]` gives all back).
- Decided (2026-12-24, nitty 130; not built yet): n8s starts subagents
  itself, as chats; then claude's `Agent` tool (2.6k) goes too. Until
  then it stays. Missing: starting a chat in the background, sending
  its return to the chat that asked, a line in `src/domain/protocol.md`.
- Decided (2026-12-25, nitty 209; built in nitties 225 to 228 on the branch
  `w-fallback`, merged into `main`): the switch to a fallback harness at claude's
  usage limit. Only headless chats are covered: on claude's own screen no
  driver sees the limit.
  - `[fallback]` with `harness` and `llm`, in any config layer; without it
    n8s never asks.
  - When a turn fails on the 5-hour or the weekly limit, n8s asks above the
    input: "claude: 5-hour limit, resets 19:20. Should I switch to pi
    (xai/grok-4.7)? [y/n]". Not on short errors such as an overload (529).
  - The session stays pinned (open point 15): `y` starts a child on the
    fallback, in the same worktree and the same conversation.
  - Its seed is made without an LLM, since claude can no longer answer: the
    original seed, the user's last line, the path of `conversation.md`, the
    worktree with `git status` and the last files edited, and "the previous
    session stopped mid-turn: check the state, then go on".
  - Asked once for all chats: `y` moves every chat the limit stopped, and new
    chats start on the fallback until the reset. After it new chats use
    claude again; moved chats stay where they are.
  - `n`: the chat stays as it is, and n8s does not ask again until the next
    limit.
  - A limit of the fallback itself is only shown: never back and forth.
  - Checked in transcripts of claude 2.1.358: the failed message has
    `error: "rate_limit"`, `apiErrorStatus: 429` and `quotaLimits` with
    `rateLimitType: "five_hour"` and `resetsAt` (Unix seconds). The weekly
    type is `seven_day`. Not seen live: a `rate_limit_event` with
    `rejected`; so the transcript is read too when the stream does not name
    the limit. Tried with a fake claude and a fake pi only
    (`tests/fallback.rs`), never at a real limit.
  - As built: only alt+y and alt+n (or the menu, or a click) answer, never a
    typed line; the permissions and questions of the chats come first. The
    answers are in `.nanonities/fallback.json`. A chat with a held line is
    not moved: its line opens its own chat, on the fallback.
- Decided (2026-12-26, nitty 240; built in nitties 243 to 245), changing the
  fallback above: it needs no config.
  - Without `[fallback]` n8s offers the other harness (claude to pi, pi to
    claude) on its default model; `[fallback]` only overrides that.
  - Answers: yes, no, never ask. "Never ask" has its own key and is kept
    in the user's `config.toml`, for every project. Still no typed `y`.
  - On yes n8s checks the login (`pi auth check`, `claude auth status`),
    and if it is missing opens the harness's own login in a popup, then
    moves the chat. For pi it first lists the providers. A harness that is
    not installed is only named.
  - pi's limits are read from its error text, and only the stopped chats
    move, since the reset may be unknown. A harness at its own limit is
    never offered.
  - As built: "never ask" is alt+q (`switch_at_limit = false`). A
    cancelled or failed login drops the yes, and the question stays.
  - Tried for real: only the CLIs' login checks and pi's list of
    providers. A real limit, a real login in the popup and pi's error
    texts in a live chat were not: those ran with fakes.
- grok and cursor: flags not checked yet; no adapter.

## Parallel work on the same files

Decided:

1. Whether a lock is needed depends on the project. A project with shared
   infrastructure (for example a test pipeline on shared containers)
   must make a second run wait; a simple project works in parallel
   freely.
2. Direction: git worktrees plus locks (details in open point 19).

## Storage

Earlier draft:

- `<project>/.nanonities/`, which ignores itself in git (a `.gitignore`
  holding `*`), so the project's own `.gitignore` is left alone.

Decided (replaces the draft's flat `.nanonities/crumbs/<id>-<slug>.md`):

- One folder per nitty, nested as the tree, as Kafka stores a topic as
  folders of files: the folder depth is the level, with no limit (UI
  point 2).
- A folder is named by its id: a sequence number for the whole project,
  like a Kafka offset: short, ordered by creation, easy to type
  (`n8s open 42`), and unchanged when the title changes. A hash is only
  needed when several machines create ids at once.
- Each folder: `nitty.md` (title, seed, state, harness, session id, in
  front matter), `return.md` (no `AGENTS.md` here any more, Shared
  knowledge point 8), and `log.md`, which is only appended
  to (seed, returns, events) and keeps the story.

Decided (as built, 2026-12-21):

- `nitty.md` holds title, state, created, harness, llm and session in
  TOML front matter; the seed is its body, so it edits by hand as plain
  Markdown. The id and the parent are not stored: they are the folder's
  name and its parent folder, so they cannot drift.
- Creating a nitty takes a lock on `.nanonities/lock`, since ids are
  unique across the whole tree.
- Closing copies `return.md` into `log.md`; `return.md` stays while the
  nitty is closed (the sidebar shows it). Reopening removes it, so while
  a nitty is open, a `return.md` means the session has written a new
  return (Closing point 5).
- A link named by an id is where a moved chat was; it is not a chat
  (Subject shift point 14).
- Continue makes a child seeded with the return, at any depth (decided
  2026-12-22, nitty 15; built in nitty 17).

Decided (2026-12-25, nitty 165; built in nitty 166), ids of topics across
clones. It replaces nitty 33's decision to keep `topics.toml` in git:

- A topic is shared once it has its own `AGENTS.md`. Only shared topics
  need an id that is the same for everyone: the name of their folder,
  `nanonities/topics/<name>/AGENTS.md` (`topics/1/` became
  `topics/n8s/`). The name stays when the title changes; the title is
  the file's first line.
- The folders are the list of shared topics. All other topics are local,
  with a plain number, unique in one clone only.
- `topics.toml`, with the chats of every topic, is in `.nanonities/`.
  Chat numbers are local too, since chats are not in git.
- Two people who pick the same name get a conflict in git: they merge
  the files, or one renames theirs.
- Not GitHub issues as ids: they need the network, an account and one
  host, and each topic would be published.
- As built, not discussed: `n8s topic share <number> <name>` makes a local
  topic shared: its folder takes the name, or a new one gets a file with
  the title. Renaming a shared topic changes its file's first line. A
  running chat is told the new path in one line, not shown the file. An old
  `topics.toml` moves on first load; one that comes back is ignored.
- Decided (2026-12-27, nitty 306): epics (`nanonities/epics/`) and shared
  topics are in git, never ignored. Only numbered topic folders are ignored,
  in the project's `.gitignore`.
- Open: a new chat joins a topic by likeness to its chats, so never by
  itself a shared topic without chats in this clone, only when moved there.

```
AGENTS.md                 root of the tree: the whole project
nanonities/kinds/         the project's rules by kind of chat, in git
.nanonities/
  nitties/
    1/                    a chat
      nitty.md  return.md  log.md
      4/                  a reply to chat 1
        9/                a reply to 4
```

## State of the code

Everything decided is built and merged into main unless its point says
otherwise; which nitty built what is in `HISTORY.md`. `ARCHITECTURE.md`, in
the root, is the short version for outsiders: processes, layers, a chat's
states, the main flows. Update it when one of those changes.

Tests: `cargo test`, with a fake harness and a private tmux server; those
that need the embedding model run with `cargo test --test shift
--test regroup -- --ignored` (640 MB the first time; they take turns on the
model); all others run with `N8S_SIMILARITY=off`.
`tests/start.rs` runs the real `n8s` in terminals of a second tmux server;
`tests/chat.rs` (once `m1.rs`) follows one chat, `tests/workspace.rs` (once
`m2.rs`) the workspace. No test is known to be flaky (nitty 327,
2026-12-28: `headless_pi` 60 of 60, `switch_login` 10 of 10).
crossterm's default event source loses a key that comes together with a resize,
until the next key: `Cargo.toml` asks for its `use-dev-tty`, and
`tests/keys.rs` checks it. That source reads nothing with a zero timeout, so a
loop that takes what is queued polls with `ui::QUEUED` (1 ms).
`tests/common/environment.rs` removes `N8S_*`, `TMUX*` and `CLAUDE*` before
any test starts, and sets one time zone, so `cargo test` also passes inside a chat; every new file
in `tests/` needs `mod common;` for it (not `keys.rs`, which starts no n8s). CI (`.github/workflows/ci.yml`) runs
`cargo fmt --check` (120 columns), clippy with `-D warnings`, and the tests;
it first ran on 2026-12-28. Its tmux is Ubuntu's 3.4, which lacks
`pane_last_output_time`: `Tmux::panes` then takes `window_activity` (nitty
323). Its stable clippy can be newer than the local one.
Its `/bin/sh` is dash, here it is bash: the fake harnesses in
`tests/common/mod.rs` must work in both (nitty 329: `read` cut by ctrl+c
returns 130 in one, 1 in the other).

Prompts starting with `<agent-message` or `<task-notification` are not
the user's lines, so they are not judged. Chat files are written through a
rename.

- The big panes, `src/ui/home`, `sidebar` and `timeline`: the root file
  (`home.rs`) holds the state; in its folder, `input.rs` turns a key or a
  click into state and what it asks for, `draw.rs` draws, `run.rs` is the
  loop, a `Pane` that does what was asked, and `tests.rs` needs no tmux. Also
  `home/{asks,known,load}.rs`, `sidebar/perform.rs`,
  `timeline/{layout,reader}.rs`.
- `src/lib.rs` holds the modules; `src/cli.rs` is the command line
  (`nanonities::cli::main`, which `src/main.rs` and the crate `crates/n8s`
  only call; nitty 321), one function per command, with the arguments in `src/cli/args.rs` and claude's
  hooks, which never fail a turn, in `src/cli/hooks.rs`:
  alone, the workspace; `init`, `new <title> [--under <id>] [--seed
  <text>]`, `list` (`*` marks a running session), `open <id>
  [--detached] [--harness] [--llm]`, `close <id> [--now]`, `continue
  <id> [--title]`, `view`; hidden, `sidebar`, `pane [<id>] [-- <command>]`,
  `classify <id>` (pi's hook), `offer <id> [--budget]` and `claude-submit`
  (claude's hook).
- Layers, from the inside out: `domain`, `store`, `harness`, `app`, `ui`,
  `cli`. Each is `src/<layer>.rs` (its modules; for `store` and `harness`
  also the code of that name) and the folder `src/<layer>/`. A module uses
  only its own layer and the ones further in; `tests/layers.rs` fails
  otherwise (unit tests are exempt).
- `src/app/run.rs`: `workspace`, `open`, `show`, `close`. `src/app/ctx.rs`: what a
  command works with (store, tmux, configuration, binary).
  `src/app/launch.rs`: `prepare`, the harness command and the state moved on.
- `src/app/headless.rs`: a driven chat's process, started, written to and
  stopped. `src/app/submit.rs`: what a line of the prompt does, closing by the
  user, alt+r, and the hint for a cold chat (UI point 35).
  `src/app/target.rs`: the chat the prompt writes to.
  `src/app/home_pane.rs`: the pane with the timeline, and what it is told.
- `src/harness/drive.rs`: `n8s drive`, the loop around a headless harness.
  `src/harness/driver.rs`: what it and the harness's driver say to each other.
  `src/harness/end.rs`: the one rule that ends a harness; it waits.
- `src/app/tmux.rs` and `src/app/tmux.conf`: n8s's server, the workspace
  window, the pane tags, `swap-pane`, `send-keys`. The server starts
  with `-f /dev/null`; n8s writes its settings to
  `.nanonities/tmux.conf` and sources them each time it opens the
  workspace.
- `src/ui/pane.rs`: `n8s pane`: the harness as a child, the card, the
  prompt (in raw mode, so ctrl+c cannot end the pane), the blank main
  area.
- `src/domain/prompt.rs`: a chat's prompt, and the prompts n8s writes.
  `src/store/selected.rs`: the selected id. `src/domain/text.rs`: cutting, wrapping and
  reading plain text. `src/store/topics.rs`:
  the topics, their ids (a local number or a shared name), sharing one.
  `src/store/oversize.rs`: which files of decisions are above their size
  limit, for the sidebar's hint (`nanonities/kinds/talk.md`, open point 1).
- `src/ui/timeline.rs`: the timeline (The composer, point 5, step a), its
  accordion and scroll bar (point 12), which `src/ui/home.rs` draws.
  `src/ui/markdown.rs`: a reply's Markdown as styled lines of a width.
- `src/domain/entry.rs`: what a transcript holds. `src/domain/turn.rs`: a chat's turns,
  made from it. `src/store/flow.rs`: which chats are one conversation:
  a path by parent, from a top chat down to one end of the tree and named by
  that end; siblings share the chats above them.
  `from` there only says what a new chat goes on from.
  `src/app/conversation.rs`: its files, the summary in a first message, and
  what was said in each chat, for `n8s find` and the search.
- `src/domain/find.rs`, the ranking of `n8s find`
  (pure); `src/app/find.rs`, the chats it looks in and their order. Agents are
  told of it in `src/domain/protocol.md` and at the end of the summary.
- `src/app/returns.rs`: the return collected from the transcript.
  `src/app/closing.rs`: a return's `## Next` starts the build when its turn ends (Closing 10 and 12). The
  sidebar's loop does it, so it needs the workspace open.
- `src/app/rows.rs`: `gather`, the state of every chat, which the sidebar shows.
  `src/app/finished.rs` counts the user's active time and the real
  hours since a chat was on screen (`finished-by-end.json`), and says which
  chats whose turn ended, with a question or without, stay in Recent chats.
  `src/domain/activity.rs`: the words for what a chat is doing, and `doing`, the
  pure function that computes it from what is seen (`Seen`). `src/app/idle.rs` ends
  idle harnesses; `src/app/screen.rs` reads whether their input is empty.
- `src/ui/sidebar.rs`: the pure model (cursor, folds, marks).
  `sidebar/tree.rs`: the two sections as trees (order, headings and their
  counts, branches, folds), on the parent/child tree it shares with
  `src/ui/map.rs` (`kin`). `sidebar/input.rs`: events to an `Action`;
  `sidebar/draw.rs`: the rendering; `sidebar/work.rs`: what waits for a
  harness to end, on threads; `sidebar/run.rs`: the loop, which also starts what is due
  (splits, shifts, handoffs, builds, relays) and ends what is idle.
- `src/domain/nitty.rs`: a nitty, `NittyId`, `SessionId`, the names of its
  files, and `Lifecycle` (`Proposed`, `Open`, `Closed`): each state holds only
  what is valid in it, and a transition consumes the old one.
  `src/domain/harness.rs`: the `Harness` enum. `src/store/record.rs`:
  `nitty.md` as text, parsed into these types once, when read;
  `tests/formats.rs` loads sample files in today's format.
  `src/store/error.rs`: the store's typed error, which names the file and has
  its cause in the message; `anyhow` only above `domain` and `store`.
  `src/store.rs`:
  the nested folders (no depth limit: `n`, continue and the cut always make
  a child), global ids, `create`, `start`, `close`, `reopen`, the
  append-only log. `src/app/create.rs`: a chat that comes out of another one
  (`continue_from`), and the first message.
- `src/domain/clock.rs`: `Timestamp` (milliseconds, parsed strictly; a time
  not known is `None`), without a date crate: UTC in files, the
  local hour and day for the statistics.
- `src/harness/approve.rs`: which permissions n8s answers
  itself: the kinds of command, the always-asked list, the approvals file.
- `src/app/mode.rs`: alt+m: the mode in the project's configuration, comments
  kept, and the running chats told.
- `src/domain/keys.rs`: `Verb`, what a key asks for; its default key, name and
  menu text; the layers `[keys]` and `[screen_keys]`, checked. tmux asks a pane
  for a verb with a private use character (`Verb::sign`, `Tmux::sign`).
  `src/ui/keys.rs`: a key event to its verb, the key bar, reading changed
  keys. `src/ui/menu.rs`: the `?` menu. `home/actions.rs` and
  `sidebar/actions.rs`: what each verb does there, the menu's first entries,
  the bar's tips. `src/domain/visits.rs`: back and forward. Tested by
  `tests/navigation.rs`, in a real terminal.
- `src/domain/config.rs`: the layers and their merging; `focus_key`.
  `src/store/config_file.rs`: reading a layer, changing one key; `N8S_CONFIG`
  names the global file.
- `src/domain/classify.rs`: the rules without a score, and `leaves`, the rule
  with one. `src/app/alike.rs`: the scores of a line, for its conversation and
  every other chat. `src/store/embedding.rs`: asks the background process for
  scores; in `embedding/`, `server.rs` is that process, `model.rs`
  Qwen3-Embedding-0.6B, `vectors.rs` the saved vectors (in
  `~/.cache/nanonities`, without any text). `src/store/cases.rs`:
  `.nanonities/similarity.jsonl`, what the user corrected.
- `src/app/regroup.rs`: which chats have a clearly better place, their moves
  and the undo; `ui/sidebar/work.rs` runs it on a thread.
- `src/app/late.rs`: `late-place`, what a chat placed without all its scores
  keeps until it is placed again. `tests/late.rs`, with a fake model.
- `src/app/late_line.rs`: `late-lines.json`, the lines sent
  without a score; `check` asks again (every 3 s, on a thread of
  `ui/sidebar/work.rs`), `go` moves one. `tests/late_line.rs`, a fake model.
- `src/app/shift.rs`: the subject cut: `judge` (shared by both hooks),
  `offer`, `keep_here`, `accept`; claude's hook (`claude_submit`).
  `src/domain/shift.rs`: `SubjectShift`, the states of a held line (on offer,
  with its `HoldReason`, or waiting for the handoff), and its transitions.
  `src/store/held.rs`: the only place that reads and writes the files of the
  cut and of the relay (`shift`, `shift-pass`, `handoff-wait`, `handoff.md`,
  `relay`), as these types. `src/harness/hooks.rs`: pi's
  extension and claude's settings file, `.nanonities/claude-settings.json`, given with `--settings` at each
  claude launch. A hook call waits at most 2 s for scores.
- `src/harness/usage.rs`: a session's numbers from its harness's files: for
  claude, the transcript's `usage` (one count per message id,
  `<synthetic>` skipped), turns, cache reads, the window; cached by the
  file's size and time. The sidebar row's `%` uses it for claude nitties. Also
  when claude's prompt cache was last used and its lifetime: `cold`.
- `src/ui/stats.rs`: the status bar's two lines, averages and medians, what was
  sent per local hour or day. `src/ui/stats_box.rs`: the statistics box
  (UI points 22 to 25), which `src/ui/home.rs` draws in the map's band.
  `src/ui/band.rs`: the band's height, and whether the map or the statistics
  have it.
- `src/app/relay.rs`: the relay (The slice, point 8). `before_tool` also
  applies the read guard. `src/domain/relay.rs`: `Relay`, the states of one
  turn, and its transitions.
- `src/app/read_guard.rs`: the read guard (The slice, point 9). One rule for
  both harnesses: Claude through `relay::before_tool`, pi through
  `n8s read-guard` on `tool_call`. Starting sizes, not a measurement:
  200 lines, 16,000 bytes.
- `src/app/fallback.rs`: the switch to the other harness at a usage limit, in
  both directions (Harness and LLM): what to ask, the answers kept, the chats
  to move, their seed. `src/domain/limit.rs`: `UsageLimit` (5-hour, weekly, or
  pi's, read from its error text), and `Hit`, a turn that failed on one.
  Tested by `tests/fallback.rs`, `tests/switch_login.rs` and
  `tests/switch_to_claude.rs`.
- codex: `src/harness/codex.rs` reads its items, live and in its transcript,
  and finds the transcript by the day in the session's id;
  `src/harness/drive_codex.rs` is its driver. Tested by
  `tests/headless_codex.rs`, the login too. Merged 2026-12-28.
- `src/app/login.rs`: the login of a harness: installed, ready, pi's providers,
  and its own login or logout in a popup: `open` for any caller, `asked` for
  `/login` and `/logout`. `src/ui/login_popup.rs`: the popup's terminal part
  (the hidden `n8s login`).
- `src/domain/slash.rs`: the slash commands n8s does itself (`Own`), and the
  filter of the list. `src/harness/commands.rs`: what each harness said it has,
  in `.nanonities/commands-<harness>.json`, written by `drive.rs`.
  `src/ui/slash.rs`: the list over the input, its state and drawing. Tested by
  `tests/slash.rs`.
- `src/app/monitor.rs`: the live line of a chat at work: `Sampler`, the CPU and
  disk of the processes below a harness (`/proc`), the wording. Only the
  sidebar samples, every 250 ms while a chat works, else each second; it
  writes `.nanonities/activity.json`, and the right side reads that,
  unless it is older than 3 s. The calls that run come from the drivers
  (`Event::Started`, `Finished`). Tested by `tests/activity.rs`.
- `src/app/net.rs`: the bytes each chat sent and received since the last look:
  those of each TCP socket from `ss`, given to the pane whose process is an
  ancestor of the socket's, without telemetry. Outside a turn, under 200
  bytes a second are ignored, and a mark moves 2.5 s after the last bytes
  (starting values, in `monitor.rs`). Tested by `tests/net.rs`.
- `src/harness/thread.rs`: a nitty's prompts, replies and folded tool calls,
  from its claude transcript. `src/ui/view.rs`: `n8s view`.
- `src/harness/pi-shift.ts`: pi's hook, written to `.nanonities/pi-shift.ts`
  and given with `-e`.
- `src/harness.rs`: the pi and claude launch commands, the protocol,
  `N8S_NITTY`/`N8S_RETURN`; a resume may carry a message.
- `src/domain/protocol.md`: the fixed instructions all kinds share;
  `src/domain/protocol-talk.md` and `src/domain/protocol-task.md`: those of a talk and
  of every other kind; `src/domain/protocol-feedback.md`: added to both when
  `contributions` is on.
- `src/app/feedback.rs`: `/feedback` and the hidden
  `n8s feedback [<id>] [--take]`: the draft, the setting, `gh` and the
  browser; `src/ui/feedback_popup.rs`: the popup. `tests/feedback.rs` runs it with a fake `gh`; no test
  may run the real one.
- `src/domain/kind.rs`: the kinds (Closing 14 to 18): the instructions and files
  of each, the `Kind:` line, a file's headings with their lines.
- `tests/common/mod.rs`: a private tmux server and a fake harness, which
  logs every line it reads (`INT` for ctrl+c). Every
  pane gets `N8S_TMUX_SOCKET` (a server other than `-L n8s`) and
  `N8S_CONFIG`, so `n8s` inside a pane reaches the same server and
  configuration.

## Milestones

1. **M1, sessions from the command line, with pi and tmux.** Finished
   (2026-12-21): see `HISTORY.md`.
2. **M2, the sidebar.** Finished (2026-12-21): see `HISTORY.md`. What
   still holds of its plan:
   - The `workspace` window: the sidebar on the left (30
     columns), the main area on the right. Every other nitty's pane
     waits in its own hidden window. Showing a nitty swaps its pane with
     the main area's (`swap-pane`): sizes are kept, the others keep
     running.
   - Every nitty runs inside `n8s pane <id>`, which runs the harness as
     its child and sets the pane option `@n8s_state` (running, ended).
     When the harness exits, a prompt appears under its last screen;
     writing there resumes the session with that message (Closing
     point 9). A closed nitty or a proposal shows a card (title, seed or
     return) with the same prompt: writing reopens or starts it (Closing
     point 2). A card is created only when its nitty is selected.
   - Marks: `!` blocked on an answer, `○` proposal, `●` running, `◆` asks,
     `✓` finished, `◌` ended, `↩` return written,
     grey for closed. The sidebar rereads the store and tmux every second
     and holds no state of its own.
   - Keys in the sidebar and in n8s's input: UI points 26 to 34.
   - `Alt+s`, bound in tmux without a prefix, moves the focus between
     the sidebar and the main area (configurable: `focus_key`); a mouse
     click does the same.
   - Keys that work from both panes are Alt+Shift, bound in tmux without a
     prefix: pi 1.9.1 binds Alt+arrows and many Alt and Ctrl letters, but
     no Alt+Shift key. `Alt+Shift+←/→` focus the sidebar or the main
     area; `Alt+Shift+↑/↓` show the previous or next nitty, the focus
     staying where it is; the letters are in UI points 30 and 33. In n8s's
     own panes these are second keys.
   - `n8s open <id>` from the command line also shows the nitty in the
     main area: one place per nitty (UI point 3).
3. **M3, claude, and the notice hook** (Shared knowledge point 3).
   Finished: both are built.

Decided (2026-12-21; built in M1, revised for M2):

4. The tmux session is `n8s-<folder>-<hash of the path>`, so two
   projects with the same folder name do not share one. Each nitty's
   pane is tagged with the pane option `@n8s` (its id): a pane moves
   between its window and the main area, and a window option would stay
   behind. Liveness comes from `list-panes -s` and `@n8s_state`.
5. `n8s open` on a closed nitty reopens it (resumes the same session); on
   an open nitty whose process ended, it resumes; on a live one, it
   shows it in the main area and attaches to the workspace.
6. `n8s close` collects the return and closes (Closing point 10); while a
   turn runs it does nothing, unless `--now` is given, which stands for x
   pressed twice. A return the session wrote is kept.
7. The harness is ended by the rule in open point 7, then its pane with
   `tmux kill-pane`; a pane without a harness gets `kill-pane` alone.
8. `--harness` that differs from a started nitty's harness is refused
   (open point 15, now decided).
9. n8s runs its own tmux server, `tmux -L n8s`, one for all projects;
   the user's `~/.tmux.conf` is never read (`-f /dev/null`), n8s sources
   its own settings instead (`src/app/tmux.conf`). They
   set `extended-keys on` (modified Enter keys reach pi),
   `escape-time 10` (esc reaches the harness at once), `mouse on`, and
   `prefix None`: pi 1.9.1
   binds `ctrl+b`, tmux's default prefix, so every key but `Alt+s` and
   the Alt+Shift keys goes to the harness. Inside the user's own tmux, n8s
   runs nested, as ssh does; without a prefix nothing collides.

Decided (2026-12-25, nitty 164), the refactoring before the first push
(plan: `discussions/refactoring.md`, only in the main working tree, not in
git). In order: baseline (test environment, rustfmt, clippy, CI, README,
licences), layout in layers (`domain`, `store`, `harness`, `app`, `ui`,
`cli`), domain types and `Lifecycle`, the shift and the relay as state
machines, the UI split, names and comments; then the first push (changed
in nitty 167: it was after `Lifecycle`). One crate; the format of the
files on disk stays.
Started (2026-12-25, nitty 170): one chat per step, each merging into the
local `main` and starting the next through `## Next`; rules and progress
are in the plan, points 23 to 26.
Decided (2026-12-25, nitty 172; it replaces nitty 167's single fresh
commit): the git history of `main` goes public, with every tracked file,
`HISTORY.md` included. Before the first push, after step 17: a full read
for anything private. The `w-*` branches stay local.
Decided (2026-12-26, nitty 260; it replaces the address rewrite of nitty
172 and of the plan's point 22): the commits are not rewritten; the
maintainer's email address and the name `humanetes-com` may stay
visible in them.

## Open points

Numbers are kept stable across both files: open point 1 and the
Project points (20, 21) are in `nanonities/kinds/talk.md`.

### Closing and persistence

2. **The x.** Settled: see Closing.
3. **Closing a parent with open children.** Decided: a chat with open
   replies closes; closing never touches the children or their processes.
   A topic is a group, not a nitty, and has no `x`.
4. **The archive.** Settled: no separate archive (Closing point 1).
   Search (`src/domain/search.rs`) covers titles, seeds and
   returns. `n8s search <words>` prints one line per hit; `/` in the
   sidebar filters while typing, up/down choose, Enter shows the chat at
   its place, esc returns to the lists as they were. All words must
   match, ignoring case; titles before seeds before returns, then newest
   first. Closed chats and proposals are found too.
   Decided (2026-12-25, nitty 170), built (2026-12-26, nitty 255): it
   also searches transcripts, only the user's prompts and the replies,
   not tool output. These hits (`said`) rank last. A plain scan, no index
   until it feels slow. `n8s search` always reads them. In the sidebar
   typing never does: the row "search the conversations" stands above the
   hits, one Up from the first, and Enter or a click on it reads them.
   With no hit it is the chosen one, so Enter goes there at once. After
   it the first `said` hit is chosen, and Enter shows it; the next letter
   filters without the conversations again. The row and its place are the
   agent's choice, not discussed.
5. **Closing everything and reopening.** Decided (2026-12-25, nitty 170):
   the files in `.nanonities/` are the only truth and the UI is a view of
   them; quitting the UI closes no nitty; one tmux session per project,
   and `n8s` joins it if it exists; processes start only when the user
   writes. One mark, `◌`, means "no live process", whatever the cause;
   there are no "interrupted" and "asleep" states.
6. **Idle processes.** Built (nitty 58, `src/app/idle.rs`):
   the sidebar ends (open point 7) the harness of a chat idle for `[idle]
   after` minutes (60), and over `[idle] cap` live processes (12) the
   longest idle first, once quiet for `[idle] quiet` minutes (5); 0
   turns `after` or `cap` off. Proposed starting values; an idle claude
   holds about 75 MB. The chat stays open and writing in it resumes the
   session. Kept: a chat that is shown, in a turn, with traffic, with a
   cut, handoff or build pending, with a child process, or whose input
   box is not seen empty (a draft, a menu, a permission prompt).
   claude's resume restores the model and permission mode (`auto` not
   checked), but a model pinned by n8s overrides a later `/model`.
   Limits: a stdio MCP server counts as a child process and keeps its
   harness; a timer inside claude (`/loop`) is not seen, and is lost.
7. **What "close" means.** Settled: see Closing. Decided (2026-12-25,
   nitty 170): the current instructions are the final wording. One rule ends the process of every
   harness: SIGTERM, up to 5 seconds of waiting, then SIGKILL; an adapter
   changes it only if its harness needs it. Built (nitty 256,
   `src/harness/end.rs`; no adapter changes it yet): for a
   close, an idle chat, the switch of screen and a driven chat. The sidebar
   closes, switches and starts builds on threads. Not on a thread: turning
   `headless` off, which waits once for all idle driven chats. Decided
   (2026-12-22): a return and a budget handoff are different. A return
   holds decisions, files, and what is left. The budget
   prompt asks for a handoff: files changed, what failed, what to do
   next. A "done" return is not a handoff.

### Subject shift

8. **Embedding, LLM, or both.** Settled: embedding only (Subject shift
   points 3-6). Decided (2026-12-25, nitty 170): no `claude -p` fallback; it
   adds delay, cost and a dependency on claude, while a wrong cut takes
   one key to refuse. If the model proves too weak, a larger local
   embedding model comes first (Subject shift point 3).
9. The two scores. Settled: Subject shift points 5 and 6.
10. What the hook does on a shift. Settled: The slice, and with
    `headless` on n8s withholds the line itself. On a harness's own
    screen, pi's `input` event withholds it; claude's `UserPromptSubmit`
    hook refuses the submit and n8s keeps the line. A prompt claude blocks
    is not written to the transcript and stays in the input, so there
    Alt+Shift+s presses Enter instead of typing the line, and a cut sends
    ctrl+c to the old pane, which empties that input.

### UI

11. **tmux or tui-term.** Decided (2026-12-25, nitty 170): tmux; tui-term is
    dropped. n8s draws the conversation itself, so tmux mostly gives the
    panes and keeps processes alive, and a full terminal emulator is much
    work for little gain. Reconsidered only if tmux blocks something
    concrete, such as Windows support.
12. **The Activity view.** (Reopened by point 25.) Decided (2026-12-25,
    nitty 170): no separate view.
    Recent chats shows the marks and what each chat waits for, and the bar
    counts the waiting ones. If something is missing, add one key that
    jumps to the next chat waiting for the user.
13. The context meter. Settled: on the nitty's row in the sidebar, not in
    the harness status line; in tokens, warning at 70k, cut at 100k (The
    slice, point 7); the numbers' source is UI point 17.

### Sessions and harness

14. Seed as the first user message, instructions in the system prompt.
    The appended system prompt is the same fixed text for every nitty
    of a kind (Closing 14)
    (the nitty id goes in the variable `N8S_NITTY`). An identical prefix
    can be cached across nitties; the seed varies, so it goes in the
    first message. Decided (2026-12-21): the first message is a
    `[nanonities]` header (id, title, return file), the paths of the files
    to read first (pointed to, not copied in; which ones: Shared knowledge
    point 8 and Closing 15 and 16), then the seed.
15. Decided (2026-12-21): a session is pinned to its harness. Once
    started, a nitty keeps its harness; only the llm may change on
    resume, if the harness allows it.
16. Settled (2026-12-21): pi sends a positional message in interactive
    mode, checked with pi 1.9.1. A seed starting with `@` is no longer a
    problem: the first message starts with the `[nanonities]` header.

### Files

17. TOML front matter (`+++`) rather than YAML: one parser for both the
    configuration and the nitties.
18. Renaming crumb to nitty. Settled: renamed in the code too on
    2026-12-21, when building started.
19. **Worktrees and locks.** Decided (2026-12-25, nitty 170):
    - a chat that builds gets a worktree, a talk does not. This is a rule
      in each project's `task.md`, not something n8s does. Each worktree
      keeps its own `target/`: a slower first build, but no waiting on
      cargo's lock. It is removed after its merge (nitty 253, `task.md`);
    - nanonities does not own locks by default: a project with shared
      infrastructure locks in its own scripts;
    - built (nitty 58, `src/app/lock.rs`): `n8s lock <name> -- <command>`
      runs a command under a named lock of the project,
      `.nanonities/locks/<name>.lock`, the same from every git worktree.
      The kernel frees it when n8s dies, and background children do not
      keep it. A second run says who holds it and waits; the sidebar
      shows `<id>: waiting for lock <name>`. Nothing is locked by
      default, and the fixed instructions do not mention it: a project
      that needs it says so in its own `AGENTS.md` or scripts. Taking a
      lock inside itself waits forever;
    - hooks enforce no lock.

### Splitting work and seeing it (open brainstorm)

Opened by the maintainer on 2026-12-26 (nitty 248), who is not satisfied
with how these three work today. Nothing here is decided yet: what is
built stays as it is until the brainstorm settles it.

23. **How siblings are created.** Today: Subject shift, "The tree", b).
    To rediscuss: when a line becomes a child, a sibling or a top-level
    chat.
24. **How work is split and managed over several conversations.** Today:
    Closing point 13, one session per independent `## Next`. To
    rediscuss: how one request becomes several chats, and how they are
    followed until all of it is done.
25. **An overview of the running jobs.** A good one is needed. The
    maintainer's idea, not settled: several lines at the bottom that show
    what is running. It reopens open point 12 (no separate Activity view).

### Extensions

22. **Plugins.** Decided (2026-12-25, nitty 170): no plugin API now. Kinds,
    project files, the `n8s` commands and the harnesses' own extensions
    cover the known needs. Periodic chats wait too: open point 1 no longer
    needs them. Reconsidered when a real user asks for something these
    cannot do.

### GUI and remote control

26. **A GUI that commands a worker on the laptop** (nitties 275 and 278).
    Decided (2026-12-27, nitty 278): the phone comes first, before the
    browser; for remote access the best lasting solution is wanted, not
    the simplest one.
    The plan, part by part: `nanonities/epics/remote-access.md`.
    Decided (2026-12-27, nitties 281 and 283):
    - A relay of our own, encrypted end to end, instead of Tailscale. It is
      open source; we also run one, free for now.
    - The chats n8s draws itself (`headless = true`) come first; the
      harnesses' own screens, through tmux, are the next step.
    - The app is in Flutter, for Android and iPhone.

    Proposed, and assumed by the plan:
    - The relay has no accounts and no message history, and deletes its
      connection logs after a few days. Its address is a setting.
    - One repository, with `app/` and `relay/`. Installing n8s brings in
      neither.
    - Android is tested first, unless the maintainer's phone is an iPhone.
