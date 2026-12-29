Invented conversations about ordinary projects, for `tests/subjects.rs`.
Nothing here was taken from a real chat.

Each file is one project, its lines in the order they were typed. `chat` is
where a line is typed; `reply` is what the agent answers to it.

- `is = "start"`: the user opens this chat with a prompt. Not judged.
- `is = "same"`: a follow-up. It should stay.
- `is = "new"`: another goal, which needs nothing of what was said before. It
  should leave. With `opens` the talk goes on in the chat it opens.

In a file whose name ends in `-one` no other chat is ever opened: every line is
judged in a project with one conversation.

The labels were written before the first scoring. Do not change one to make a
result better: correct it only when it is wrong by the definitions above.
