// Pi hook for a nitty. n8s writes this file and passes it with -e.
// A new subject is withheld; n8s opens a child unless Alt+Shift+s stays.
// A turn's context (tokens, window, percent, turns, model, curve) is written
// for the sidebar and the status bar.
// Driven (headless, `--mode rpc`), n8s judged the line before it sent it, and
// its driver writes the `waiting` mark: one line may take several agent runs.
// A large read or a dumping command is blocked on `tool_call`, before the text exists.

export default function (pi) {
  const exe = process.env.N8S_EXE;
  const id = process.env.N8S_NITTY;
  const ret = process.env.N8S_RETURN;
  if (!exe || !id || !ret) return;
  const driven = !!process.env.N8S_DRIVEN;
  const dir = ret.replace(/[/\\][^/\\]*$/, "");

  pi.on("input", async (event, ctx) => {
    if (event.source !== (driven ? "rpc" : "interactive")) return;
    const text = event.text ?? "";
    if (!text.trim() || text.startsWith("/")) return;
    try {
      const fs = await import("node:fs");
      const { spawnSync } = await import("node:child_process");
      const pass = dir + "/shift-pass";
      // The line goes through: the notice, if a shared file changed, and
      // the notes queued for this chat are added after it.
      const through = () => {
        const ran = spawnSync(exe, ["notice", id], { input: text, encoding: "utf8" });
        const note = ran.status === 0 ? String(ran.stdout || "").trim() : "";
        return note ? { action: "transform", text: text + "\n\n" + note } : { action: "continue" };
      };
      if (driven) return through();
      if (fs.existsSync(pass)) {
        fs.unlinkSync(pass);
        return through();
      }
      const lines = userLines(ctx);
      const payload = JSON.stringify({ lines, reply: lastReply(ctx), message: text });
      const ran = spawnSync(exe, ["classify", id], { input: payload, encoding: "utf8" });
      const verdict = String(ran.stdout || "").trim();
      // Several subjects: `split`, then where the parts go.
      const split = verdict.startsWith("split ") ? verdict.slice(6) : null;
      if (ran.status !== 0 || (verdict !== "shift" && verdict !== "budget" && split === null)) return through();
      const budget = verdict === "budget";
      const how = budget ? ["--budget"] : split !== null ? ["--split=" + split] : [];
      const held = spawnSync(exe, ["offer", id, ...how], { input: text });
      if (held.status !== 0) return through();
      ctx.ui.notify(
        budget
          ? "over budget: this session writes a handoff, then a child opens unless you press alt+shift+s"
          : split !== null
            ? "several subjects: each new one opens a chat unless you press alt+shift+s"
            : "new subject: a child opens unless you press alt+shift+s",
        "info",
      );
      return { action: "handled" };
    } catch (e) {
      ctx.ui.notify(String(e), "error");
      return { action: "continue" };
    }
  });

  // Runs before the `input` event, so the line is never judged or sent.
  pi.registerCommand("feedback", {
    description: "Suggest an improvement to n8s: shown to you before it is sent",
    handler: async (args, ctx) => {
      try {
        const { spawnSync } = await import("node:child_process");
        const { dirname } = await import("node:path");
        const ran = spawnSync(exe, ["feedback", id, "--take"], { input: args ?? "", encoding: "utf8", cwd: dirname(ret) });
        if (ran.status !== 0) ctx.ui.notify(String(ran.stderr || ran.error || "n8s feedback failed").trim(), "error");
      } catch (e) {
        ctx.ui.notify(String(e), "error");
      }
    },
  });

  // Before the tool runs. `tool_result` is too late: the text is already stored.
  // A nested call is checked too; its result is stored as well.
  pi.on("tool_call", async (event, ctx) => {
    if (event.toolName !== "read" && event.toolName !== "bash") return;
    try {
      const { spawnSync } = await import("node:child_process");
      const payload = JSON.stringify({ tool_name: event.toolName, tool_input: event.input, cwd: ctx.cwd });
      const ran = spawnSync(exe, ["read-guard"], { input: payload, encoding: "utf8" });
      const reason = ran.status === 0 ? String(ran.stdout || "").trim() : "";
      if (reason) return { block: true, reason };
    } catch {
      // At worst a large read is stored.
    }
  });

  // The session's own edit of a file: n8s does not note it back to it.
  pi.on("tool_result", async (event, ctx) => {
    if (event.isError || (event.toolName !== "edit" && event.toolName !== "write")) return;
    try {
      const { resolve } = await import("node:path");
      const { spawnSync } = await import("node:child_process");
      const { path, content, edits } = event.input;
      const file = resolve(ctx.cwd, String(path).replace(/^@/, "").replace(/^~(?=\/)/, process.env.HOME ?? "~"));
      const input = JSON.stringify({ tool_input: { file_path: file, content, edits } });
      spawnSync(exe, ["edited"], { input, encoding: "utf8" });
    } catch {
      // At worst the edit is noted back.
    }
  });

  // The turn ended: the session waits for the user.
  pi.on("agent_end", async () => {
    if (driven) return;
    try {
      const fs = await import("node:fs");
      fs.writeFileSync(dir + "/waiting", "");
    } catch {
      // A mark in the sidebar; a failed write must not break the turn.
    }
  });

  const curve = [];
  pi.on("turn_end", async (_event, ctx) => {
    try {
      const usage = ctx.getContextUsage?.();
      if (usage && (usage.percent != null || usage.tokens != null)) {
        const fs = await import("node:fs");
        if (usage.tokens != null) curve.push(usage.tokens);
        const out = {
          percent: usage.percent != null ? Math.round(usage.percent) : null,
          tokens: usage.tokens ?? null,
          window: usage.contextWindow ?? usage.window ?? ctx.model?.contextWindow ?? null,
          turns: userLines(ctx).length,
          model: ctx.model?.id ?? null,
          peak: curve.length ? Math.max(...curve) : null,
          curve: curve.slice(-200),
        };
        fs.writeFileSync(dir + "/usage", JSON.stringify(out));
      }
    } catch {
      // The meter is a hint. A failed write must not break the turn.
    }
  });
}

function userLines(ctx) {
  const entries = ctx.sessionManager?.getBranch?.() ?? ctx.sessionManager?.getEntries?.() ?? [];
  const lines = [];
  for (const entry of entries) {
    const message = entry?.message ?? entry;
    if (message?.role !== "user") continue;
    const text = textOf(message.content);
    if (text) lines.push(text);
  }
  return lines;
}

// The assistant's text since the last user message: the reply the new line
// may be answering. Thinking and tool calls are left out.
function lastReply(ctx) {
  const entries = ctx.sessionManager?.getBranch?.() ?? ctx.sessionManager?.getEntries?.() ?? [];
  const parts = [];
  for (const entry of entries) {
    const message = entry?.message ?? entry;
    if (message?.role === "user") parts.length = 0;
    else if (message?.role === "assistant") {
      const text = Array.isArray(message.content)
        ? message.content.filter((b) => b?.type === "text").map((b) => b.text ?? "").join("\n")
        : textOf(message.content);
      if (text.trim()) parts.push(text);
    }
  }
  return parts.join("\n");
}

function textOf(content) {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  return content.map((b) => (typeof b === "string" ? b : b?.text ?? "")).join("");
}
