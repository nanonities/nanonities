# n8s — how n8s is designed and built

The n8s topic's file (Shared knowledge points 7–9 of the root
`AGENTS.md`). The root holds the model, the terms, shared knowledge, the
working rules and open points 1, 20, 21; a section named here without a
file is there. The marks **Decided**, **Proposed** and **Earlier draft**
mean what the root says.

Before a session is cleared, every decision it made about n8s itself
must be written here.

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
   means stay. The default is the cut. The parent stays open either way.
3. The seeds differ. A subject cut's seed is the user's line plus a
   pointer to the parent. A budget cut's seed is the handoff just written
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
7. Order: the withhold on a new subject first (pi), then the meter, then
   the budget cut on that meter's threshold, measured before the number
   is locked (open point 13), then the memory cap.
   Built (nitty 20): the budget cut, for pi and claude. A line judged the
   same subject, sent while the context is at or over `[budget] cut`
   (100k tokens; 0 turns it off), waits one second
   as a subject cut does (`Alt+Shift+s` stays, also while the handoff is
   written); then n8s types the handoff prompt (`harness::handoff_prompt`,
   never judged), keeps the line in `handoff-wait`, and once the session
   has written `handoff.md` a child of the same nitty opens, seeded with
   the handoff and the line. A subject cut wins over a budget cut. The
   row's `%` turns yellow at `[budget] warn` (70k tokens), red at
   the cut. Measured (nitty 62) on 442 claude transcripts: 58% of all
   context sent was sent above 140k (70% of 200k). Simulated, a cut at
   100k saves about 44% of it, at 140k 36%, at 200k 26%, at 300k 15%.
   Decided (2026-12-23, nitty 62): the budget is in tokens, cut at 100k,
   warning at 70k. As a percent it had a hole: past 200k n8s takes the
   window as 1M, so 70% became 700k, which no session reached. When pi
   reports only a percent, it is taken of 200k. A model whose window is
   under 100k is never cut. The memory cap is built too: open point 6.

Decided (2026-12-24, nitty 135; built for claude in nitty 136, `src/relay.rs`):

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
   - Checked with a real claude at 40k and 50k: two handovers, the task
     finished in the third session. Each child started at 15k tokens, of
     which 14k is what every session starts with; the task needed no
     rereading, so what a real build rereads is still not measured.
     claude writes its transcript late, so the request can come one step
     after the limit.
   - Why not lower: replayed on the 37 claude sessions of this project
     that passed 100k (today's cost = 100), if each new session rereads
     15k tokens: cut at 50k 282, at 70k 128, at 100k 106, at 120k 101, at
     150k 99; at every request 316. The reread size is assumed, not
     measured. Text entering the context is 46% of the cost, rereading the
     context 32%, output 22%. So the relay is there for the length of a
     build, not to save money; reading less is what saves.

## The composer (decided 2026-12-22)

n8s hides the harness's screen and draws the conversation itself. This
replaces UI point 1's thread panel and its channel/message/thread
mapping in the view. Architecture point 1 still holds: the harness
runs, headless; a harness of our own is a later option.

Decided:

1. Decided (2026-12-23, nitty 49; it replaces the column of collapsed
   prompts): the right pane is one timeline, a single scroll of all
   chats, of every topic, in the order the user wrote (since nitty 87:
   last opened, point 21). A cut never
   replaces the screen: it draws a divider (id, title, "new chat",
   topic) and the new chat goes on below it. The logic underneath
   (subject shift, placement, a new session) does not change.
   One block per chat (nitty 64, point 12): writing again in an older
   chat moves it, whole, to the bottom, in the same session.
   One input, always at the bottom, names its target (`→ title`, without the id, nitty 118): the last
   block's chat by default, another when one is selected in the timeline
   or in the left pane. Subject shift still judges each line.
   Why: with one session per screen, a cut made the conversation vanish,
   and the user felt lost.
2. Decided (2026-12-23, nitty 49; it replaces "one thread expanded at a
   time"): several chats are visible at once. How they fold: point 12
   (nitty 64). The
   left pane is the index: a click scrolls the timeline to the chat (it
   replaces UI point 5's swap once the timeline is built).
3. (Rows and breadcrumb: `n8s view` as built; the timeline of point 1
   replaces them in the right pane.) The list stays flat, as in Slack. A nitty's children (the cuts made
   from it) are new rows in the list, not rows nested in the expanded
   thread. The tree still records where each thought came from (model
   point 2). Decided (2026-12-22, nitties 13 and 15): collapsed rows show
   their depth with an indent of at most 3 steps, and a `↳5` mark past
   that. The expanded thread moves flush left at full width, whatever its
   depth, with one breadcrumb line above it (`# topic › 4 › 9 › 17`),
   as an outliner zooms into a node. Esc or `←` collapses it back into
   its place. The tree has no depth limit (UI point 2).
4. Topics are groups the embedding makes by similarity, not nitties:
   no session, no seed. The left pane holds only these topics and the
   global stats.
5. Build order: tmux stays as it is; first a read-only thread view from
   the transcripts (claude's are already parsed, `src/usage.rs`); then
   the headless drive with n8s's own input, claude first, pi second.
   The read-only view is built (nitty 20): `n8s view`, rows in tree
   order, one thread open at a time, flush left under its breadcrumb,
   tool calls folded to one line, claude transcripts only (a pi nitty
   shows its seed and return). The topics by embedding are built
   (nitty 24, point 6). The headless drive is built: steps b and c below.
   Decided (2026-12-23, nitty 49), the next steps: a) the timeline,
   read-only, in the upper part of the right pane, above the real harness
   (pi's transcripts need a parser), to test whether the user stops
   feeling lost; b) claude headless with n8s's own input, and a key that
   opens the raw harness screen; c) pi headless.
   Step a is built (nitty 50, `src/timeline.rs`; merged into main in
   nitty 56): a pane over the upper half of the right side, claude's and
   pi's transcripts. Proposed (built this way, not confirmed): a click on
   a divider gives that chat the keyboard; typing in the timeline goes to
   the main area; Alt+Shift+PageUp scrolls it from anywhere; more than 3
   tool calls in a row fold to a count and the last one.
   Step b is built (nitty 58, `src/{home,headless,drive,drive_claude}.rs`),
   behind `headless = true`, off by default: the right
   side is one timeline with one input that names its target; claude runs
   with `-p` and stream-json in a hidden pane; n8s judges each line before
   claude has it; Alt+Shift+r opens claude's own screen and back, never
   both at once. A harness without a driver keeps its own screen.
   Permission prompts arrive only with `--permission-prompt-tool stdio`,
   which `--help` does not list (claude 2.1.357). Risk: `-p` skips
   claude's folder-trust dialog. Proposed: answers need Alt (alt+y once,
   alt+a always, alt+n no, alt+1-9 for options); a line written during a
   turn waits for its end; `/clear` is refused, since it would change the
   session. Not built: image paste, Markdown styling.
   Step c is built (nitty 58, `src/drive_pi.rs`), behind the same
   setting: pi runs with `--mode rpc` (checked with 1.11.0).
   Decided (2026-12-23, nitty 68; built, merged into main in nitty
   84): a permission is asked
   in plain words. First what the chat wants, after the action ("67 wants
   to run a command. Allow it?", "wants to edit `<file>`"), then the
   model's description, then the command on one grey line. alt+v or a
   click opens the full text, scrollable, and closes it. The timeline
   shows only the short line. The description is the model's and nothing
   checks it: a short command is always shown whole, and a shortened one
   says so.
   Decided (2026-12-24, nitty 124; built on branch `w-hide-steps`,
   merged): what is grey shows while the chat works, and hides once the
   answer is there. As built: the steps of an answered turn become one
   grey line under the prompt, `▸ 14 steps`; a click opens (`▾`) and
   hides them. Steps are the tool calls and the one-line remarks between
   them; longer text stays, since it may be an answer given before the
   chat went on working. A turn without an answer (interrupted) hides
   nothing. `n8s view` and the harness's own screen are unchanged.
6. Decided (2026-12-22, nitty 25; built in nitty 24, `src/topics.rs`,
   stored then in `.nanonities/channels.toml`): groups stay still. A new
   top-level nitty joins the topic holding its most similar nitty when
   the similarity reaches `[shift] join_above` (0.40, measured in
   nitty 62), or opens a new topic. Nothing regroups by itself. A
   topic takes its first nitty's title. Without the model, each
   top-level nitty gets its own topic. The sidebar and `n8s view` show
   a `# topic` heading with its nitties one step in; `n8s view`'s
   breadcrumb starts at the topic. By hand: `n8s topic list`,
   `n8s topic move <nitty> [<topic>]`, `n8s topic rename
   <topic> <title>`.

Proposed (nitty 11, not confirmed point by point):

7. A closed nitty's thread ends with its return; writing there reopens
   it (Closing point 2).
8. Headless modes: claude `-p --input-format stream-json
   --output-format stream-json` with `--resume`, and
   `--permission-prompts` (listed in claude 2.1.355's help; its values
   not checked); pi `--mode rpc`.
9. What gets simpler: the withhold reads the line before any harness,
   so claude's blocking hook, the ctrl+c and the Alt+Shift+s Enter
   trick go away, one path for every harness; tmux is needed only to
   keep processes alive (open point 11).
10. What becomes n8s's job: Markdown wrapping, tool calls folded to one
    line, streaming, permission prompts, `/` commands, esc, model
    switching, image paste. A fallback key opens the raw harness screen
    for anything not built yet.
11. (Nitty 49) The timeline suggests a memory the new session does not
    have ("do it as you said"). So the divider says "new chat" clearly,
    and the seed also points to the last reply of the block just above,
    not only to the parent.
    Built (nitty 58): a subject cut saves the last reply of the chat the
    line was typed in as `above.md` in the new chat's folder. The first
    message's header points to it, to be read only if the line refers
    back to it. It is not in the seed, so placement and titles do not
    change. The budget cut keeps its handoff.

Decided (2026-12-23, nitty 64; built and merged in nitty 66):

12. The timeline is an accordion, in headless mode, which is turned on
    for this project. tmux panes must fit the window, so stacked harness
    screens cannot scroll as one plane; no minimum height is needed, since
    an open chat takes the height of its text.
    - Sending a new prompt folds every other chat to one line: mark, id,
      prompt (cut with `…`), state. Open, a chat shows its whole prompt.
    - One chat open at a time (2026-12-23, nitty 91; it replaces "other
      open chats stay open"): choosing a chat, with a click, with
      `Alt+Shift+↑/↓` or in the left pane, opens it, aims the input at it
      and folds every other one. What was clicked stays under the mouse
      when it can (replaced by point 21 for a folded line). Merged into main (nitty 100) together with point 18, so
      "chat" here means conversation.
    - An automatic subject cut goes on in the same conversation (point 18),
      so the chat the line came from stays in view above the new one.
    - One block per chat; writing in it moves it to the bottom, and so
      does opening it (point 21).
    - A scroll bar on the right edge whenever there is more than fits;
      click and drag work.
    - `Alt+Shift+↑/↓` go to the chat above or below in the timeline's
      order, open it and aim the input at it. With a harness's own screen
      in the main area they walk the sidebar's list, as before.
13. A sidebar or timeline left running from an older build is restarted
    when the workspace is opened or repaired. A sidebar older than the
    timeline took the timeline's pane for the main area, so each new chat
    split the right side once more (nitty 64).
    Built (nitty 66, `Tmux::tidy`): a sidebar, timeline or home pane
    carries `@n8s_build`, the size and time of the binary it was started
    from; one that differs from the file there now, or has none, is
    restarted. Never the pane that calls, nor a chat's. Timelines in
    hidden windows end; extra chats in the workspace window go to hidden
    windows, still running.

Decided (2026-12-23, nitty 70; built in nitty 66):

14. The accordion's details: a folded line shows the chat's first prompt;
    after a restart only the chat the input writes to is open; a click on
    an open chat's heading aims the input at it and does not fold it; the
    keyboard stays where it is on `Alt+Shift+↑/↓`. The read-only pane
    (`headless` off) has one block per chat too, but no folding and no bar.

Decided (2026-12-23, nitties 67 and 71; built, merged into main in
nitty 84):

15. Closing, writing and shortcuts on the right side, in headless mode:
    - Closing a chat folds it to its grey line, and the input becomes a
      new prompt, so there is always somewhere to write. Writing in a
      closed chat still goes on there (reopen).
    - The shared keys (alt+shift: n new, x close, c continue,
      h harness, s stay, r own screen, arrows) are on the key bar, not in
      the panes (the status bar, point 15a). Plain `n`,
      `x`, `c` stay in the sidebar. Renaming a topic moves from `r` to
      `t`, so that `r` has one meaning.
    - A clickable `✕` at the top right of the input box closes the chat
      the box names; each open chat's heading in the timeline has one too.
      The box's status text (chat, harness, state) is on its lower edge
      (nitty 112; built and merged into main).
    - The line under the input reports the result ("66 closed", "a turn
      is running: again to cut it and close"), whichever side or key asked.
      On a closed chat, `x` or `✕` folds it and gives a new prompt.

Decided (2026-12-23, nitties 73 and 82; built in nitty 83, merged
into main in nitty 84):

16. Permissions, in headless mode. The keys replace those in point 5.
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
    - Decided (nitty 106; built in nitty 107, merged into main; auto mode
      set in nitty 110): auto mode is turned on for this project, and a
      `PreToolUse` hook for `Bash` (`n8s claude-gate`, `approve::gate`) that
      n8s installs in its claude chats answers "ask" for the always-asked
      commands, so those still come to the queue. It never allows; what it
      cannot read, or a hook that cannot run, is asked. Checked with real
      claude 2.1.357 in auto mode: `git push`, `sudo` and `rm -r` outside
      were asked, a harmless command was not. The process that opens a chat
      writes the hook, so `permission_mode = "auto"` is set only after the
      merge, a build and a restart of n8s. Left for later: a question at
      n8s's first start in a project that offers auto mode.
    - Decided (nitty 110; built in nitty 111, `src/mode.rs`): alt+m, from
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

Decided (2026-12-24, nitty 98; built in nitty 99 and merged into main, `src/flow.rs`):

18. Conversations. A chat records the chat its line was typed in; chats
    linked this way are one conversation, whatever their place in the tree.
    The tree parent is not used for this: placement goes by meaning, so it
    is often another chat (18 of 38 cuts since nitty 41).
    - Right pane: a conversation is one continuous flow, with no divider,
      id or "new chat" inside it. It replaces the divider of points 1 and
      11, and "one block per chat" (points 1 and 12): the block that folds,
      opens and moves to the bottom is the conversation.
    - A line written there goes to its latest chat, wherever the user has
      scrolled. `n` starts another conversation, and so does the case below.
    - Decided (2026-12-24, nitty 104; built in nitty 105 and
      merged into main in nitty 108): when the last reply of
      the chat being left ends with a question, a subject cut starts a
      separate conversation, so the question is not buried. The old one folds
      to one line, still `◆`; choosing it lets the user answer there. The new
      chat keeps its link for the summary (point 19). Every other cut,
      budget cuts and builds included, stays in the same flow.
      As built, not discussed: the mark is `apart` in `nitty.md`; an n8s
      built before this cannot read a file that has it. A question counts
      when it is in the last paragraph of the last reply
      (`classify::ends_asking`). Of a split line, each new part is then a
      conversation of its own and the first is shown; when a part stays in
      the session, the chat is not left and nothing is marked.
    - Recent chats: one row per conversation, showing its latest chat, with
      the most urgent mark of its chats (Chats and topics, point 8). (Chats by topic is removed:
      Chats and topics, point 8.)
    - During a cut's one-second wait, the line under the input says
      `new context · alt+shift+s stay`, then it goes away.
    - Proposed, built this way: `x` closes the whole conversation; `n8s close`
      still closes one chat, and so does `x` with `headless` off.
    - As built, not discussed: the link is `from` in `nitty.md`; for older
      chats it is read from the seed's first line. An n8s built before this
      cannot read a `nitty.md` with `from`. The latest chat is the one the
      user wrote in last. The urgency of marks: `!`, `●`, `◆`, then the
      rest. The heading names the conversation's first chat, the folded line
      its latest. A chat chosen further up can still be answered by typing
      when it asks a question.
19. A new chat is self-contained. It starts with two things: a) a summary
    of the chats it came from, in its context; b) access to their
    conversations as Markdown files. When a line refers to something the
    session does not have ("apply the colour I told you"), it reads the
    nearest one, then the one before, until it finds it; it asks only when
    it is not there or still unclear. "Came from" is point 18's link.
    Proposed: n8s writes both without a model: the summary is each earlier
    chat's title and the user's prompts, shortened, with a size limit.
    As built: each chat's `conversation.md` (prompts and replies, no tool
    calls) is written again when a chat comes out of it; it names the one
    before it. The summary holds the last 8 prompts of each chat, 200
    columns each, 4000 bytes in all (starting values). It replaces point 11's
    `above.md`. Subject shift does not read the header or the seed's first
    line, which name other subjects. Tried with a real claude: it read the
    right file, two chats back.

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
      `alt+shift+↑ last conversation`.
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
      `alt+shift+↑` goes first through what is shown, then brings in the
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

## Chats and topics (decided 2026-12-23, nitties 41 and 43)

The words are in the root's Terms. These replace whatever below says
otherwise.

1. (Replaced by point 8: one list, no Chats by topic.) The left pane has
   two lists. **Recent chats** on top: flat, the last 7
   (a starting value); a chat moves to the top only when the user writes
   in it, never when an agent prints. Below a clear separation, **Chats by
   topic**. A chat shows in both; both rows open the same session; the
   open chat is bold in both.
2. Position never depends on activity: topics in creation order, chats in
   creation order with the newest at the bottom, replies under their chat.
   Closed chats stay in place, greyed. Activity shows only as a mark:
   running, waiting for you, or done.
   Decided (2026-12-23, nitty 47): the marks show the harness's network
   traffic. While bytes flow, `●` is a cyan spinner; `◆` and `↩` keep
   their shape and turn cyan. Real bytes, not the turn: a still `●` may
   be a local tool or a silent model. Built and merged (`src/net.rs`).
3. Decided (2026-12-23, nitty 63; it replaces the prompt box): no box
   with the selected chat's prompt across the top. It repeated what the
   right pane shows and moved everything below it at each selection.
   Nothing takes its place. The right pane shows a cut prompt only on
   the line of a folded chat (nitty 64, The composer, point 12); the short
   title is for the left pane only.
4. One key, `n`, new prompt. `N` (new channel) is removed. The user writes
   the whole prompt; n8s puts it in the closest topic or opens a new one,
   and the status line says where (`42 → # n8s`).
   Decided (2026-12-23, nitty 44): the prompt is written in the right
   pane, never in the sidebar. With no chat shown, the right pane is the
   new prompt and has the keyboard, as when claude opens; `n` shows it
   there and moves the keyboard to it. Built and merged
   (`src/compose.rs`). Proposed (built this way, not
   confirmed): esc goes back to the selected chat; the unsent text is
   kept in `.nanonities/draft`; alt+enter is a new line.
   The new prompt waits at most 100 ms for a key, then draws again:
   crossterm misses a resize that comes before its first poll, and the
   prompt stayed garbled until the next key (nitty 58; it was the flaky
   step of `tests/m2.rs`). Any full-screen pane needs such a timed
   redraw.
5. No reply key: to go deeper the user writes in the chat's session, and
   subject shift makes the reply when needed.
6. A wrong guess is fixed with a key: one moves a chat to another topic,
   one renames a topic.
7. The old word goes: `n8s channel` becomes `n8s topic`, and
   `nanonities/channels/` becomes `nanonities/topics/`.
8. Decided (2026-12-24, nitties 113 and 114; built in nitty 115 on branch
   `w-recent-list`, merged): the left pane
   holds only **Recent chats**, at full height, still 30 columns. The list
   by topic goes: 18 of 20 topics held one top-level chat. Topics stay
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
    - Decided (nitty 113): a conversation that came out of another is
      indented under it, and the group is placed by the newest line written
      in any of it. Apart from each other, the two looked unrelated.
    - Decided (nitty 119; built on branch `w-closed-chats`, merged):
      two sections, Recent chats and below it **Closed chats**.
      Decided (nitty 118; built on branch `w-recent-live`, merged; it replaces "only
      the open ones"): Recent chats holds what is running, asks, or waits
      for the user; finished, stopped and closed chats are below. The state
      the row shows decides. Nothing is closed by moving down: a line
      written in it brings it back up.
      Decided (nitty 122; built on branch `w-row-speaks`, merged): a conversation's
      row takes its state from its latest chat. A chat resumed without a message whose process
      is gone is stopped, not "waiting for you".
      As built, not discussed: a proposal is in Recent chats. Each section has the order and
      indent above; a row whose parent is in the other section goes under
      the nearest one above it in its own, else to the left edge. A
      section without chats has no heading.
    - Proposed: the list has no limit of 7; it scrolls.
    - As built, not discussed: "came out of" is the link `from` of a chat
      marked `apart`, not its place in the tree. A row shows the most urgent
      mark of its chats (`!`, `●`, `◆`, `✓`, then the rest), and the second
      line is of the chat that has it. An ended process keeps `◌`, a return
      `↩`; the second line still says what it asked, or when it finished
      (local time, a date when not today). The timeline's folded lines use
      the same marks. An older chat of a conversation has no row: `/` finds
      it.
    - Later, not approved for building: a big view of the same list over the
      whole window, on a key. The map of which chat came from which is a
      band above the conversation instead (UI point 21).

Built (nitty 43; merged into main): all of the above. Keys: `m` moves the
selected chat (by topic name or number, empty for a new topic; a reply
stays with its chat), `r` renames its topic (to become `t`: The composer,
point 15). The sidebar writes the selected id
to `.nanonities/selected`. "You wrote" is the file `wrote` in the nitty's
folder; "waiting for you" is the mark `◆` or `✓` (point 8), the file `waiting`, set by
claude's `Stop` hook and pi's `agent_end`. A permission prompt or
a question inside a turn, on claude's own screen, shows `◆` too (built in
nitty 62): claude's `PermissionRequest`
hook runs `n8s claude-ask`, which writes the file `asking`; no hook tells
that it was answered, so the sidebar reads the pane until claude's input
box is back. `asking` is not `waiting`: the turn still runs, so `x` still
asks twice and idle never ends it. Checked with claude 2.1.357. Not checked by hand: the keys and the mouse in a real terminal, a real claude
and pi.

Proposed (built this way, not confirmed): `x` closes a top-level chat,
which was refused while a top-level nitty was a topic.

## Subject shift

Decided:

1. A command decides whether a message opens a new subject, and where the
   new nitty goes (child or sibling), so that the flow feels natural.
   The user confirms or overrides with one key.
2. It may use a local embedding or a configured LLM. Both stay options
   (open point 8).
3. Decided (2026-12-22): the cut itself is The slice. The first
   classifier is `model2vec-rs` with `minishlab/blink-8M`: static, no
   key after the download, the same text gives the same vector. A
   larger model waits until this one has been counted on real
   transcripts and cannot tell a new subject from the same one.
4. Decided (2026-12-22): an unsure score offers the cut. No model is
   called to break the tie. A wrong cut is one key to refuse; a missed
   cut is the long session.
5. Decided (2026-12-22): the line is compared to a window of recent
   user lines in this nitty, plus its title. Not to the whole
   transcript, and not to tool output.
6. Decided (2026-12-22): a short line is not classified. The minimum
   length is configuration. The word count and the scores are measured
   on real transcripts before they are locked. Now: 4 words and a window
   of 8 user lines (starting values), cosine 0.35 (`minishlab/blink-8M`;
   0.55 until nitty 62). Below it offers the cut.
   Measured (nitty 62) on 94 claude transcripts with 3 or more user
   lines: 364 lines never scored (short, answers, closing), 614 scored.
   A line against its own session is "cut"; against a random other
   session it is wrongly "kept" (same project / another project):
   0.55: 80% cut, 2% / 1% kept; 0.40: 68%, 6% / 3%; 0.35: 61%, 12% / 7%;
   0.30: 53%, 21% / 13%. Real changes of subject inside a session count
   as cuts here, so the first number is an upper limit. The model hardly
   tells the two apart. Decided (2026-12-23, nitty 62): 0.35. Proposed,
   not confirmed: then a larger model (point 3). Placement, against the 62 nitties: at `place_above`
   0.40, 16% of lines from other projects still find a parent, 7% at
   0.45, 2% at 0.50; of this project's lines 65%, 45%, 35%. Topics, at
   `join_above` 0.40: 4% and 32%. Decided (2026-12-23, nitty 62):
   `place_above` 0.45; `join_above` stays 0.40.
7. Decided (2026-12-22): the first withhold is pi only. Claude submits
   are not blocked yet (open point 10). Built for claude the same day,
   as the seed of nitty 2 asked: see open point 10.
8. Decided (2026-12-22): the new nitty is a child of the current one, or
   a sibling if this one is already a thread reply. The one key means
   stay, not a choice of parent. As built: always a child, at any depth
   (the sibling rule went with the depth limit, UI point 2). Decided
   (2026-12-22, nitty 14): placement follows meaning. A new nitty is a
   child or a sibling only when it is one semantically, never because of
   where the user was typing. Decided (2026-12-22, nitty 15): the new
   nitty goes under the most similar nitty on the current path: under
   the current nitty (deepen), under its parent (branch), under a
   higher ancestor, or at the top when nothing is similar enough. Depth
   then follows meaning, not how long the user typed. Built (nitty 20,
   `shift::placement`): each nitty of the path is scored by its title and
   seed; below `[shift] place_above` (0.45, point 6)
   for all of them, the new nitty is a top-level chat. Without the model it stays
   under the current nitty.
   Decided (2026-12-22, nitty 28): placement is scored against the
   whole tree, not only the current path: the new nitty goes under the
   most similar nitty anywhere. It is always a new child with its own
   session, seeded with the line and a pointer to its parent; the match
   changes where it sits, never what any session holds. Built (nitty
   38, `shift::placement`; merged into main in nitty 39): it scores every
   nitty of the tree (closed and proposed ones too) by title and seed; a
   tie goes to the deeper, then the newer one; below `place_above` for
   all, the new nitty is a top-level chat.
9. Decided (2026-12-22): the confirm is an Alt+Shift key, not a dialog
   inside the harness. The withheld line waits one second. Doing
   nothing opens the child. `Alt+Shift+s` sends the line back into the
   session it was withheld from. The sidebar shows the context fraction
   a pi turn reports, and does not cut on that fraction.
10. Decided (2026-12-22): a session's first line is never judged. It is
   the seed with its `[nanonities]` header and belongs to its own nitty.
   Before this, each new claude nitty cut its own seed again (nitties
   6, 7, 8 and 9, 10 of this project). Built in `shift::judge`, shared by
   both hooks.
11. Decided (2026-12-22, nitty 18): a closing request is never judged.
   It has no subject of its own: nitty 16's "done, write the return"
   (5 words) scored as a new subject and opened nitty 18. As built in
   `classify::is_closing`, called by `shift::judge`: the handoff prompt
   n8s types, or a line of at
   most 8 words holding `return`, `close`, `closing` or `done`. The word
   list and the length are starting values, not a measurement. Built in
   nitty 24: a line holding both `write` and `return` is a closing
   request at any length.
12. Decided (2026-12-22, nitties 29 and 30): a line holding several
   subjects is split automatically, as a whole line is cut: no proposal.
   It is split only at boundaries the user marked (numbered points,
   paragraphs), never inside a sentence. Each new part's seed holds the
   whole line with its own part marked. The parts wait one second;
   `Alt+Shift+s` refuses the split and sends the whole line to the
   current session.
   Built (nitty 58, `src/split.rs`, `shift::commit_split`): the parts
   are the numbered points (1, 2, 3 in order) or else the paragraphs; a
   paste, an answer to the last reply, a closing request and a first
   line are never split; a short part joins its neighbour. Proposed: a
   part is new only under `[shift] split_below` (starting value 0.30; 0
   turns the split off) for the session's subject and for every part
   that stays; new parts alike share a chat; the parts that stay are
   typed into the session, which stays shown; without any, the first new
   chat is shown; a split wins over the budget cut. Replayed on 940
   lines: 15 had several parts, none split at 0.30, 2 at 0.40, both
   doubtful; of 124 made-up pairs of unrelated lines 48 split.
   A new prompt is split too (built in nitty 62; `shift::new_prompt`,
   from the new prompt and from the headless input): each subject opens a top-level chat, the first is shown. It
   waits its second in `.nanonities/new-split`; `Alt+Shift+s` keeps one
   chat. "A first line is never split" now holds only for a seed, when
   its session gets it.
13. Decided (2026-12-22, nitties 29 and 30): the line is also compared
   to the session's last reply (only the last one; point 5 still
   excludes the rest of the transcript and tool output). A line whose
   numbers match the numbered points of the last reply is an answer and
   is never cut. Evidence: nitties 29 and 30 were both cut from lines
   that answered the previous reply's questions. The numbers are built (nitty 36,
   `classify::is_answer`; merged into main in nitty 37): the reply's points are the
   lines that start an ordered item (`4.`, `4)`, also bold, heading or
   bullet); the line answers when one of its standalone whole numbers
   (not `0.55`, `1.2.3`, `v2`) is one of them. An answer skips the
   score; the budget cut still applies. claude reads the reply from the
   transcript, pi's hook sends it as `reply`. Replayed: the line of
   nitty 29 ("4. … 8. your thoughts?") now stays; nitty 30's ("yes to
   automatic split, …") was still cut, since it answered by words, with
   no number.
   Answers in words: built in nitty 54 (merged into main in nitty
   55). A line also stays when it opens with a yes or no (`y`, `yes`,
   `no`, `I agree`, `I confirm`; not `ok`, which often only acknowledges)
   and the reply asked a question (`classify::is_yes_no`), or when its
   best score against one line of the reply reaches `[shift]
   answer_above` (0.45; `classify::reply_score`). Line by line, since a
   whole reply blurs the match. Measured on this project's chats: of 41
   real cuts, 11 more now stay (26 with numbers and closing requests);
   2% of lines paired with an unrelated reply reach 0.45, 5.4% reach
   0.40. Still cut: "build it here in a worktree" (0.33) and "is this
   built or not?" (0.11), too few shared words.
14. Decided (2026-12-22, nitties 29 and 30): placement has no toggles.
   With whole-tree placement (point 8), child and sibling are only two
   possible parents; the one key means stay or not, never where. A
   wrong place is fixed later by a move command, as `n8s topic move`
   does for topics; a move changes no session.
   Built (nitty 58, `src/moves.rs`): `n8s move <id> [<parent>]`, with
   its replies; without a parent it becomes a top-level chat in the
   topic it was in. In the sidebar, `m` then `>42` puts a chat or reply
   under chat 42; empty takes a reply to the top level. The folder is
   renamed and a link stays at its old path, since a session was told
   absolute paths: what it writes there still arrives. The store skips
   links. Proposed: links are never cleaned up; the next line's notice
   carries the new parent's `AGENTS.md`.
15. Decided (2026-12-24, nitty 104; built in nitty 105 and
   merged into main in nitty 108): over the budget, a line
   is the same subject only from 0.55 (a setting of its own, `[shift]
   same_above_over_budget`), not 0.35. The
   session is left anyway, so a wrong cut costs little: only the handoff.
   The answer rules (point 13) stay as they are. Evidence: a line about
   permissions scored 0.37 against nitty 102, over budget, and went on as
   its handoff's child, burying the question 102 had asked.

Rejected (2026-12-22, nitty 28):

3. A line never goes into another nitty's session: no jump, no merge,
   not even offered. Move forward, never revive an old context; a
   similar nitty only decides where the new one is placed (point 8).

Earlier draft:

4. A hook on the harness's input (pi's `input` event, claude's
   `UserPromptSubmit`) runs `n8s classify` on the user's message
   **before** it is sent. The embedding is local (model2vec-rs: static
   embeddings, pure Rust, microseconds, no key). A branch's seed is the
   user's own message plus a pointer to the parent; the current session
   never receives the message.
5. An embedding model does not generate text, and the same text gives
   the same vector: it is deterministic.
6. Optional: the session's own model may propose up to 3 nitties when it
   sees a fork. Off by default, switched on per project.
7. Short messages ("ok, go") are not classified. The threshold, the
   window and the minimum word count are configuration, measured on real
   pi and claude transcripts before the first release.

## The LLM boundary (earlier draft, reopened)

The first draft said nanonities never calls a model and holds no key; the
only LLM is the one the harness runs inside a session. Decided subject-shift
point 2 reopens this (open point 8).

| Inside a session (LLM) | Outside (deterministic, nanonities) |
|---|---|
| judging that the work is done | the tree, the nitty files, their states |
| writing a return, only when asked or before a build (Closing 10-13) | writing every other return, from the transcript; starting, resuming, ending harness processes |
| optional: proposing nitties it notices (off by default) | hooks: reading the input, writing files |
| | the subject-shift check (embedding, or an LLM: open point 8) |
| | the context meter, read from the transcript's usage |
| | the fixed instructions given to every session |
| | editing a seed by hand, creating a nitty by hand, export |

- Decided (2026-12-23, nitty 48): closing calls no model; n8s collects
  the return (Closing point 10).

## Closing

Decided:

1. Closing removes nothing: the story is kept. A closed chat stays in its
   place, greyed (Chats and topics point 2, 2026-12-23; before, it moved
   below the open ones). There is no separate archive view.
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
   (graceful first, then SIGTERM), release the lock. Only the user's key
   ends a process; a session never ends itself. Changed by point 12: the
   user's yes to a build counts as that key.
8. Decided (2026-12-21): when the session writes a return (point 10), it
   writes it to the nitty's `return.md` with its normal write tool: no shell needed. A session cannot read an
   environment variable without a shell, and the fixed instructions are
   the same for every nitty, so the path is given in the header of the
   first message (open point 14).
   `N8S_NITTY` and `N8S_RETURN` are still set, for hooks.
9. When a nitty's process has ended (idle, reboot, closed), its pane
   still shows the last screen and a prompt; writing there resumes the
   session with the message (UI point 2 above).

Decided (2026-12-23, nitties 48, 52 and 56):

10. Closing calls no model. n8s writes `return.md` from the session's
    transcript (`src/closing.rs`): the title and first prompt, the files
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
6. The first draft's "hand the whole screen to the harness, as git hands
   over to an editor" is dropped: it allows one session at a time
   (model point 4).

Proposed:

7. An Activity view, as in Slack, marking each nitty **waiting for you**
   (its turn ended), **running** or **done** (with its return).
8. tmux first: n8s runs as the sidebar in a left pane, each session lives
   in its own tmux window, and a click joins its pane into the main
   area. Sessions survive closing the terminal window (tmux detaches).
   Cost: tmux becomes a dependency. tui-term comes later, and only if the
   tmux prototype proves the layout and tmux becomes a limit (open point
   11).
9. n8s knows which nitties have a live process and focuses the existing
   pane instead of resuming a second time. Decided (2026-12-21): liveness
   comes from tmux, not from pid files (Milestones, M1).
   Decided (2026-12-21): tmux first; the details are in Milestones, M2.

Earlier draft:

10. Rust: one binary with nothing to install; ratatui for the terminal
    UI.
11. A graphical mind map, if wanted, comes later as a read-only export
    (markmap). Extending a mind-map app (Freeplane, h-m-m) was set aside:
    it gives the drawing, not the hard part, which is running and closing
    sessions. XMind is not open source.

Decided (2026-12-21):

12. `n8s` alone opens the workspace, as `slack` opens Slack: the sidebar
    on the left, the selected nitty's session in the main area, the
    others running underneath. It creates the project's tmux session or
    joins it if it exists; closing the terminal detaches, and `n8s`
    again finds everything as it was. Changed (nitty 101): the sessions
    and the left pane, yes; the right pane starts empty (The composer,
    point 20).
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
    15a. Decided (2026-12-24, nitty 109; built and merged into main):
    the key bar, tmux's status line, one row under both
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
19. The sidebar (left pane) also shows global averages over all
    nitties, for example the average session length, and perhaps
    graphs. Proposed: length as turns and as peak context tokens;
    graphs as one-line sparklines (ratatui `Sparkline`) of the context
    at each turn and of cache reads per day.
20. Build order: the claude usage reader, the bar for the shown nitty,
    the global stats, pi's token counts. All built (nitty 20):
    `src/stats.rs`; the pane options `@n8s_stats` and `@n8s_global`;
    the sidebar's foot shows the average turns and peak context, and a
    sparkline of cache reads per day. pi's hook writes JSON (tokens,
    window, percent, turns, model, curve) to the nitty's `usage` file.

Decided (2026-12-24, nitties 123 and 125), the map:

21. A band of at most 12 rows above the conversation shows which chat came
    out of which, as lanes from left to right; `alt+shift+m` shows or hides
    it, from either pane. Built (nitties 125 and 126, `src/map.rs`;
    merged into main); tried in a real tmux with a copy of this
    project's chats.
    As built, not discussed: no ids, a click opens a chat, the wheel
    scrolls. `home.rs` draws it, not a tmux pane, so it is not there with
    `headless` off or on a harness's own screen. It shows all chats but
    proposals, also those a start hides. The first chat that came out of
    another continues its lane, the others drop below; a long lane keeps
    its newest end after `‹ N earlier`. A closed chat has a dim title and
    no mark. A window under 30 rows does not show it. On or off is the
    file `.nanonities/map`, off at first.
    Decided (nitty 137; built and merged into main): a switch at the right
    end of the left pane's first heading (`map ○─`, `map ─●`) turns the map
    on and off with a click. As built, not discussed: the file is the only
    state, both panes read it; the switch scrolls away with its heading.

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
  15). The launch command is already built. A real claude session has
  not been run through `n8s`.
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
  `ScheduleWakeup`, `RemoteTrigger`). Measured on claude 2.1.358 with a
  one-line prompt: 27.5k tokens on the first request and 29.7k on the
  second, once the connectors have loaded; now 18.7k and 18.8k. Skill
  is 7.2k of it, connectors 2.2k, scheduling 1.6k.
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
  its return to the chat that asked, a line in `src/protocol.md`.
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
  front matter), `AGENTS.md` (the summary for everything below, Shared
  knowledge point 5), `return.md`, and `log.md`, which is only appended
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

```
AGENTS.md                 root of the tree: the whole project
.nanonities/
  nitties/
    1/                    a chat
      nitty.md  AGENTS.md  return.md  log.md
      4/                  a reply to chat 1
        9/                a reply to 4
```

## State of the code

Revised to the decided model on 2026-12-21, then M1 and M2 built the
same day. On 2026-12-22 the subject shift was built for pi, then for
claude: it is no longer left out. Nitty 20 built placement by meaning,
the status bar, the budget cut and `n8s view`. Nitty 24 built the
notice (`src/notice.rs`) and the topics (`src/topics.rs`, `n8s
topic`); merged into main in nitty 25. Nitty 34 built the topic's
file (`topics::agents_of`, Shared knowledge point 7 of the root):
`topics.toml` in `nanonities/topics/`, the first message and the
notice include `nanonities/topics/<id>/AGENTS.md`; merged into main.
Nitty 36 built the answer rule of subject shift (point 13,
`classify::is_answer`); merged into main in nitty 37. Nitty 38 built
whole-tree placement (point 8, `shift::placement`); merged into main in
nitty 39. Nitty 43 built Chats and topics, the rename of channels to
topics included, and fixed the global stats line on tmux 3.8. Nitties 48
and 56 built Closing points 10 to 13 (`src/closing.rs`); merged into
main in nitty 57. `cargo test`
passes (151 unit tests, and `tests/*.rs`; five tests
that need `minishlab/blink-8M` run with `cargo test -- --ignored`).

Nitty 58, one subagent per piece: `src/{split,moves,search,lock,idle,note}.rs`, `above.md`, own edits kept out of the notice, chat files
written through a rename, pi headless (`src/drive_pi.rs`). Nitty 59:
prompts starting with `<agent-message` or `<task-notification` are not
the user's lines, so they are not judged. Both merged into main in nitty
60; tested with the fake harness, not tried by hand. Nitty 62,
merged into main: the waiting mark for questions, the waiting count,
the split of new prompts, the measured thresholds. New tests:
`tests/{above,moves,search,lock,idle,headless,headless_pi}.rs`. Nitty 66:
The composer, points 12 and 13; tested with the fake harness and through a
real tmux client, not with a real claude; `tests/outdated.rs`. Nitty 83:
The composer, points 5, 15 and 16, merged into main in nitty 84;
tested with the fake harness, and with two real claude chats. Nitty 102:
The composer, point 20 (`run::start`, `headless::begin`); `tests/start.rs`
runs the real `n8s` in terminals of a second tmux server. Run from a chat
that n8s drives, `cargo test` needs the `N8S_*` variables unset: with
`N8S_DRIVEN` set, five hook tests fail.

- `src/lib.rs` holds the modules; `src/main.rs` is the `n8s` binary:
  alone, the workspace; `init`, `new <title> [--under <id>] [--seed
  <text>]`, `list` (`*` marks a running session), `open <id>
  [--detached] [--harness] [--llm]`, `close <id> [--now]`, `continue
  <id> [--title]`, `view`; hidden, `sidebar`, `pane [<id>] [-- <command>]`,
  `classify <id>` (pi's hook), `offer <id> [--budget]` and `claude-submit`
  (claude's hook).
- `src/run.rs`: `workspace`, `prepare` (the harness command and the
  state moved on), `open`, `show`, `close`.
- `src/tmux.rs` and `src/tmux.conf`: n8s's server, the workspace
  window, the pane tags, `swap-pane`, `send-keys`. The server starts
  with `-f /dev/null`; n8s writes its settings to
  `.nanonities/tmux.conf` and sources them each time it opens the
  workspace.
- `src/pane.rs`: `n8s pane`: the harness as a child, the card, the
  prompt (in raw mode, so ctrl+c cannot end the pane), the blank main
  area.
- `src/prompt.rs`: a chat's prompt, and the selected id. `src/topics.rs`: the topics.
- `src/timeline.rs`: the timeline (The composer, point 5, step a), its
  accordion and scroll bar (point 12), which `src/home.rs` draws.
- `src/closing.rs`: the return collected from the transcript; a return's
  `## Next` starts the build when its turn ends (Closing 10 and 12). The
  sidebar's loop does it, so it needs the workspace open.
- `src/sidebar.rs`: the pure model (order, marks, keys to actions), the
  ratatui rendering (indent of at most 3 steps, then `↳N`), the event
  loop.
- `src/nitty.rs`: the store: the nested folders (no depth limit: `n`,
  continue and the cut always make a child), global ids, states
  `proposed`/`open`/`closed`, `create`, `start`, `close`, `reopen`,
  `continue_from`, the append-only log, the first message.
- `src/clock.rs`: UTC dates and times without a date crate.
- `src/approve.rs`: which permissions n8s answers
  itself: the kinds of command, the always-asked list, the approvals file.
- `src/mode.rs`: alt+m: the mode in the project's configuration, comments
  kept, and the running chats told.
- `src/config.rs`: the layers and their merging; `focus_key`;
  `N8S_CONFIG` names the global file.
- `src/classify.rs`: the verdict, the window, the cosine of
  `minishlab/blink-8M`.
- `src/shift.rs`: the subject cut: `judge` (shared by both hooks),
  `offer`, `stay`, `commit`, the `shift` and `shift-pass` files, the
  context fraction pi writes; claude's hook (`claude_submit`, the user
  lines of a claude transcript) and its settings file,
  `.nanonities/claude-settings.json`, given with `--settings` at each
  claude launch. A hook call takes about 50 ms once the model is cached.
- `src/usage.rs`: a session's numbers from its harness's files: for
  claude, the transcript's `usage` (one count per message id,
  `<synthetic>` skipped), turns, cache reads, the window; cached by the
  file's size and time. The sidebar row's `%` uses it for claude nitties.
- `src/stats.rs`: the status bar's two lines, the sidebar's averages.
- `src/relay.rs`: the relay (The slice, point 8).
- `src/net.rs`: which nitties have traffic: the bytes of each TCP socket
  from `ss` (Linux only; without it the marks never move), once a second,
  given to the pane whose process is an ancestor of the socket's. Under
  200 bytes a sample is ignored, and a mark moves 2.5 s after the last
  bytes (starting values). Tested by `tests/net.rs`.
- `src/thread.rs`: a nitty's prompts, replies and folded tool calls,
  from its claude transcript. `src/view.rs`: `n8s view`.
- `src/pi-shift.ts`: pi's hook, written to `.nanonities/pi-shift.ts`
  and given with `-e`.
- `src/harness.rs`: the pi and claude launch commands, the protocol,
  `N8S_NITTY`/`N8S_RETURN`; a resume may carry a message.
- `src/protocol.md`: the fixed instructions.
- `tests/common/mod.rs`: a private tmux server and a fake harness, which
  logs every line it reads (`INT` for ctrl+c). Every
  pane gets `N8S_TMUX_SOCKET` (a server other than `-L n8s`) and
  `N8S_CONFIG`, so `n8s` inside a pane reaches the same server and
  configuration.

## Milestones

Decided (2026-12-21):

1. **M1, sessions from the command line, with pi and tmux.** Done when
   three nitties run in parallel, one closes with a return, a new one
   continues from it, and another reopens its session, all through `n8s`.
   - `n8s open <id>`: starts a proposal's session or resumes a closed
     or ended one, in a tmux window named after the nitty, in one tmux
     session per project; a live window is focused, never started twice.
   - Liveness comes from tmux (`list-windows`), not from pid files: it
     is derived, never stored (open point 5).
   - `n8s close <id>`: see Closing points 10 and 11 (2026-12-23);
     `--now` closes in the middle of a turn. The window is ended after
     the state is saved.
   - `n8s continue <id>`.
   - The pi adapter only; claude next.
   - Left out: the sidebar, subject shift, hooks and notices, worktrees,
     the Activity view, the context meter, idle processes.
2. **M2, the sidebar**: `n8s` alone opens the workspace (UI points
   12-14); the ratatui list in a left tmux pane: topics, messages,
   threads, states; Enter shows the nitty's pane in the main area; n,
   x and continue as keys. Plan, decided
   2026-12-21 (point B in that brainstorm):
   - `n8s` with no arguments creates or joins the project's session and
     attaches to its `workspace` window: the sidebar on the left (30
     columns), the main area on the right. Every other nitty's pane
     waits in its own hidden window; closing the terminal detaches.
   - Showing a nitty swaps its pane with the main area's (`swap-pane`):
     sizes are kept, the other sessions keep running.
   - Every nitty runs inside `n8s pane <id>`, which runs the harness as
     its child and sets the pane option `@n8s_state` (running, ended).
     When the harness exits, a prompt appears under its last screen;
     writing there resumes the session with that message (Closing
     point 9). A closed nitty or a proposal shows a card (title, seed or
     return) with the same prompt: writing reopens or starts it (Closing
     point 2). A card is created only when its nitty is selected.
   - The sidebar: the list of Chats and topics, point 8.
     Marks: `○` proposal, `●` running, `◆` asks, `✓` finished, `◌` ended, `↩` return written,
     grey for closed. A key hint line at the bottom, where an input
     opens when needed. It rereads the store and tmux every second and
     holds no state of its own.
   - Keys in the sidebar: `↑↓`/`jk` move and show the nitty in the
     main area, the focus staying in the sidebar; Enter or `→` shows it
     and focuses it; `n` a new chat from a typed prompt (title: its
     first line, seed: all of it), started at once, as on first run;
     `m` moves the chat to another topic, `r` renames its topic (to
     become `t`: The composer, point 15); `/`
     searches (open point 4); `x` closes, asking for a second press within 3 s while a turn runs;
     `c` continue; `q` detaches.
   - `Alt+s`, bound in tmux without a prefix, moves the focus between
     the sidebar and the main area (pi does not bind it; configurable);
     a mouse click does the same.
   - Decided (2026-12-22, after the first try): keys that work from both
     panes, bound in tmux without a prefix. In the main area every
     other key belongs to the harness, and plain arrows are pi's own.
     pi 1.9.1 binds Alt+arrows and many Alt and Ctrl letters, but no
     Alt+Shift key, so the family is Alt+Shift:
     `Alt+Shift+←/→` focus the sidebar or the main area;
     `Alt+Shift+↑/↓` show the previous or next nitty, the focus staying
     where it is; `Alt+Shift+n/x/c` do what `n`/`x`/`c` do, on the
     nitty in the main area (`n` moves the focus to the sidebar's
     input).
     The hint lines show them. `Alt+s` stays.
     Decided (2026-12-22): `Alt+Shift+h` toggles the new nitty's harness
     between pi and claude (Harness and LLM).
   - `n8s open <id>` from the command line also shows the nitty in the
     main area: one place per nitty (UI point 3).
   - Left out: the "waiting for you" mark (needs M3's hooks), renaming,
     the context meter, subject shift (the last two built after
     M2, on 2026-12-22).
   - Tests: the sidebar's model (tree order, key to action) is pure and
     unit-tested; rendering through ratatui's `TestBackend`;
     `tests/m2.rs` end to end on a private tmux socket with the fake
     harness.
3. **M3, claude, and the notice hook** (Shared knowledge point 3).

M1 status: built and tested with a fake harness. Run with the real pi
on 2026-12-21: the seed arrives as the first message and the session
answers (open point 16). Not yet checked with the real pi: `n8s close`
twice (the return written, then the window ended).

M2 status: built and tested with a fake harness on 2026-12-21. Not yet
checked by hand: `n8s` attached in a real terminal, Alt+s, the
Alt+Shift keys (Konsole) and mouse clicks, the sidebar's width after a resize, nesting inside the user's
tmux, and whether pi takes a positional message on resume (the card's
prompt depends on it).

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
7. The process is ended with `tmux kill-pane` (SIGHUP); a graceful exit
   per adapter is still open point 7.
8. `--harness` that differs from a started nitty's harness is refused
   (open point 15, now decided).
9. n8s runs its own tmux server, `tmux -L n8s`, one for all projects;
   the user's `~/.tmux.conf` is never read (`-f /dev/null`), n8s sources
   its own settings instead (`src/tmux.conf`). They
   set `extended-keys on` (modified Enter keys reach pi),
   `escape-time 10` (esc reaches the harness at once), `mouse on`, no
   status bar (the sidebar replaces it), and `prefix None`: pi 1.9.1
   binds `ctrl+b`, tmux's default prefix, so every key but `Alt+s` and
   the Alt+Shift keys goes to the harness. Inside the user's own tmux, n8s runs nested, as
   ssh does; without a prefix nothing collides.

## Open points

Numbers are kept stable across both files: open point 1 and the
Project points (20, 21) are in the root `AGENTS.md`.

### Closing and persistence

2. **The x.** Settled: see Closing.
3. **Closing a parent with open children.** Decided: a chat with open
   replies closes, and stays in its place, greyed, as the heading of its
   replies; closing never touches the children or their processes. A
   topic is a group, not a nitty, and has no `x`.
4. **The archive.** Settled: no separate archive; closed nitties move
   back in the same list (Closing point 1).
   Built (nitty 58, `src/search.rs`): search over titles, seeds and
   returns. `n8s search <words>` prints one line per hit; `/` in the
   sidebar filters while typing, up/down choose, Enter shows the chat at
   its place, esc returns to the lists as they were. All words must
   match, ignoring case; titles before seeds before returns, then newest
   first. Closed chats and proposals are found too. Still open:
   transcripts.
5. **Closing everything and reopening.** Slack keeps everything. Proposed:
   the files in `.nanonities/` are the only truth and the UI is a view of
   them; quitting the UI closes no nitty; one tmux session per project,
   and `n8s` joins it if it exists; after a reboot, a nitty without a
   live process shows as interrupted; "interrupted" and "asleep" are
   derived, never stored; processes start lazily, when the user writes.
6. **Idle processes.** Built (nitty 58, `src/idle.rs`):
   the sidebar ends (SIGTERM) the harness of a chat idle for `[idle]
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
7. **What "close" means.** Mostly settled: see Closing. Still open: the
   exact sentences, and how each adapter ends its process. Decided
   (2026-12-22): a return and a budget handoff are different. A return
   holds decisions, files, and what is left. The budget
   prompt asks for a handoff: files changed, what failed, what to do
   next. A "done" return is not a handoff.

### Subject shift

8. **Embedding, LLM, or both.** Partly settled (2026-12-22): see Topic
   shift points 3–6. No key of n8s's own, and no `/login`, for
   this. The first classifier is `minishlab/blink-8M`. If a model is
   used at all, it is `claude -p` of the claude CLI, not a login inside
   pi, and not on every line. Not decided yet: whether that fallback is
   built.
9. The two scores. Settled (2026-12-22): the comparison is a window of
   recent user lines plus the title, not a centroid of the whole
   session. The model is point 8. The scores stay open until measured.
10. What the hook does on a shift. Partly settled (2026-12-22): see
    The slice and Subject shift point 7. pi's `input` event can withhold
    the line. Built for claude (2026-12-22): claude's `UserPromptSubmit`
    hook refuses the submit, n8s keeps the line, the new nitty is
    created, and Alt+Shift+s sends that same line into the old session.
    Checked with claude 2.1.355: a blocked prompt shows "operation
    blocked by hook", the reason and the original prompt, is not written
    to the transcript, and stays in the input. So for claude Alt+Shift+s
    presses Enter instead of typing the line, and a cut sends ctrl+c to
    the old pane, which empties that input. Not yet run by hand through
    `n8s` with a real claude.

### UI

11. **tmux or tui-term.** tmux is a separate program that runs inside any
    terminal (Konsole included); n8s only sends it commands and never
    sees inside the panes. tui-term is a ratatui widget: with
    `portable-pty` and a VT parser, n8s itself becomes the multiplexer.
    Its power: n8s owns the screen and every byte (live state per nitty,
    the sidebar beside the sessions). Its risk: n8s must be a correct
    terminal emulator for full-screen apps (escape sequences, colours,
    mouse, alternate screen, resize, paste, keyboard protocols, Unicode
    widths, scrollback, fast redraws) and must decide which keys belong
    to whom. Proposed: tmux first (UI point 8). With The composer, tmux
    no longer shows a harness; it may only keep processes alive, and a
    small background process could do that instead.
12. The Activity view: what it shows, its order, and the marks in the
    sidebar.
13. The context meter. Decided (2026-12-22): shown on the nitty's row
    in the sidebar, not in the harness status line. Two marks, a warning
    and the budget cut at a higher fraction. pi reports the fraction
    when a turn ends. The first build shows it and does not cut. Settled
    (2026-12-23, nitty 62): in tokens, 70k and 100k. Claude's number is
    settled (2026-12-22): the transcript's `usage` (UI point 17).

### Sessions and harness

14. Seed as the first user message, instructions in the system prompt.
    The appended system prompt is the same fixed text for every nitty
    (the nitty id goes in the variable `N8S_NITTY`). An identical prefix
    can be cached across nitties; the seed varies, so it goes in the
    first message, with the ancestors' summaries (Shared knowledge
    point 5). Decided (2026-12-21): the first message is a `[nanonities]`
    header (id, title, return file), the paths of the ancestors'
    `AGENTS.md` to read first (pointed to, not copied in), then the seed.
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
19. **Worktrees and locks.** Proposed:
    - a worktree per nitty that changes code, optional; talk-only
      nitties need none. A fresh worktree has no dependencies or build
      output, so its first build is slow (in Rust, its own `target/`; a
      shared `CARGO_TARGET_DIR` avoids the rebuild, but cargo's lock
      then serialises the builds);
    - nanonities does not own locks by default: a project with shared
      infrastructure locks in its own scripts;
    - built (nitty 58, `src/lock.rs`): `n8s lock <name> -- <command>`
      runs a command under a named lock of the project,
      `.nanonities/locks/<name>.lock`, the same from every git worktree.
      The kernel frees it when n8s dies, and background children do not
      keep it. A second run says who holds it and waits; the sidebar
      shows `<id>: waiting for lock <name>`. Nothing is locked by
      default, and the fixed instructions do not mention it: a project
      that needs it says so in its own `AGENTS.md` or scripts. Taking a
      lock inside itself waits forever;
    - enforcing locks through hooks (claude's `PreToolUse`, pi's tool
      events) is possible but not needed at first.

### Extensions

22. **Plugins**, as pi has extensions: what a plugin can hook into. The
    first candidates are the `AGENTS.md` shrinker and promoter (open
    point 1). Proposed: such a task may simply be a nitty with a fixed
    seed, started periodically, so it needs no plugin API.
