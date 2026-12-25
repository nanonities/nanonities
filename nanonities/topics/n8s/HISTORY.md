History of the n8s topic: read it only when needed; what holds now is in `AGENTS.md` next to it.

# n8s — history

Moved out of `AGENTS.md` on 2026-12-24 (nitty 141), word for word: finished
milestones, how things were built, replaced designs, measurements. Where a
passage was shortened rather than removed, its full old text is here, so
part of it may still hold. The headings give the section and point it
came from.

## The slice

### Point 7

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

### Point 8, the check and the replay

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

## The composer

### Points 1 and 2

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

### Points 4 and 5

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

### Point 6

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

### Points 8 to 11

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

### Point 12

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

### Point 13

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

### Point 15, keys and the ✕

    - The shared keys (alt+shift: n new, x close, c continue,
      h harness, s stay, r own screen, arrows) are on the key bar, not in
      the panes (the status bar, point 15a). Plain `n`,
      `x`, `c` stay in the sidebar. Renaming a topic moves from `r` to
      `t`, so that `r` has one meaning.
    - A clickable `✕` at the top right of the input box closes the chat
      the box names; each open chat's heading in the timeline has one too.
      The box's status text (chat, harness, state) is on its lower edge
      (nitty 112; built and merged into main).

### Point 16, its first line

16. Permissions, in headless mode. The keys replace those in point 5.

### Point 16, the hook that asks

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

### Points 18 and 19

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
    - Decided (2026-12-24, nitty 138; built on branch `w-stay-joined`,
      merged): every cut stays in the conversation, also when the chat
      being left ended with a question. It replaces nitty 104's separate
      conversation: the old chat stood alone, still asking "Shall I build
      it", after the user had answered in the new one. The question stays
      readable above, and an answer goes to the latest chat, which can read
      the conversation. `apart` in `nitty.md` is still read and has no
      effect, so chats split before are joined again.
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

## Chats and topics

### Points 1 to 8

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

### Point 8, the two sections

    - Conversations are not indented under each other any more (nitty 138):
      none comes out of another one (The composer, point 18).
    - Decided (nitty 119; built on branch `w-closed-chats`, merged):
      two sections, Recent chats and below it **Closed chats**.
      Decided (nitty 118; built on branch `w-recent-live`, merged; it replaces "only
      the open ones"): Recent chats holds what is running, asks, or waits
      for the user; finished, stopped and closed chats are below. The state
      the row shows decides. Nothing is closed by moving down: a line
      written in it brings it back up.
      Decided (nitty 122; built on branch `w-row-speaks`, merged): a conversation's
      row takes its state from its latest chat. Decided (nitty 138; built on
      branch `w-stay-joined`, merged): an older one decides it only
      in the middle of a turn (`!`, `●`), never with a question its last
      turn ended with. A chat resumed without a message whose process
      is gone is stopped, not "waiting for you".
      As built, not discussed: a proposal is in Recent chats. Each section has the order
      above. A
      section without chats has no heading.

### How it was built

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

### Points 6 to 8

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

### Points 10 and 11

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

### Points 12 to 14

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

### Point 15

15. Decided (2026-12-24, nitty 104; built in nitty 105 and
   merged into main in nitty 108): over the budget, a line
   is the same subject only from 0.55 (a setting of its own, `[shift]
   same_above_over_budget`), not 0.35. The
   session is left anyway, so a wrong cut costs little: only the handoff.
   The answer rules (point 13) stay as they are. Evidence: a line about
   permissions scored 0.37 against nitty 102, over budget, and went on as
   its handoff's child, burying the question 102 had asked.

### Earlier draft, points 4 to 7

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

## Closing

### Point 1

1. Closing removes nothing: the story is kept. A closed chat stays in its
   place, greyed (Chats and topics point 2, 2026-12-23; before, it moved
   below the open ones). There is no separate archive view.

## UI

### Point 6

6. The first draft's "hand the whole screen to the harness, as git hands
   over to an editor" is dropped: it allows one session at a time
   (model point 4).

### Points 8 and 9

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

### Point 12

12. `n8s` alone opens the workspace, as `slack` opens Slack: the sidebar
    on the left, the selected nitty's session in the main area, the
    others running underneath. It creates the project's tmux session or
    joins it if it exists; closing the terminal detaches, and `n8s`
    again finds everything as it was. Changed (nitty 101): the sessions
    and the left pane, yes; the right pane starts empty (The composer,
    point 20).

### Point 15a

    15a. Decided (2026-12-24, nitty 109; built and merged into main):
    the key bar, tmux's status line, one row under both
    panes. It shows the shared keys, after the sidebar's own while the
    sidebar has the keyboard. The panes show only the keys of what is
    typed in them (`↵ send`, `esc cancel`). The numbers stay on the border.

### Points 19 and 20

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

### Point 21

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

## Harness and LLM

### Claude through the claude CLI

- Decided (2026-12-22): Claude models are reached through the `claude`
  CLI, as an optional harness, not through a login inside pi. pi stays
  available. A nitty is pinned to the harness it started on (open point
  15). The launch command is already built. A real claude session has
  not been run through `n8s`.

### A smaller start, measured

- Decided and built (2026-12-24, nitties 129 to 131): a claude chat
  starts without the claude.ai connectors, the `Skill` tool and the
  scheduling tools (`CronCreate`, `CronDelete`, `CronList`,
  `ScheduleWakeup`, `RemoteTrigger`). Measured on claude 2.1.358 with a
  one-line prompt: 27.5k tokens on the first request and 29.7k on the
  second, once the connectors have loaded; now 18.7k and 18.8k. Skill
  is 7.2k of it, connectors 2.2k, scheduling 1.6k.

## State of the code

### What each nitty built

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

## Milestones

### M1, M2, M3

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

### Point 9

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

### Points 3 and 4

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

### Points 8 to 10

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

### Point 13

13. The context meter. Decided (2026-12-22): shown on the nitty's row
    in the sidebar, not in the harness status line. Two marks, a warning
    and the budget cut at a higher fraction. pi reports the fraction
    when a turn ends. The first build shows it and does not cut. Settled
    (2026-12-23, nitty 62): in tokens, 70k and 100k. Claude's number is
    settled (2026-12-22): the transcript's `usage` (UI point 17).
