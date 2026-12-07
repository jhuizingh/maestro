# Plan: kiro-cli (and Kiro Crew) as agent options in maestro

Task `jbh-q700`. Written 2026-12-02. Status: **implemented through baton 0.53.0** (4f, the kiro decoder,
last), except 2e (moving the work context) and Phase 3; each phase's *Status* paragraph says what landed.

maestro assumes Claude Code everywhere. This plan covers what kiro-cli and Kiro Crew are, where
maestro is coupled to Claude Code, how close kiro-cli can get to parity, the seam that should come
first, and phased tasks with the open decisions for the maintainer.

**Why.** The motivating case is an employer moving off Claude Code to Kiro, providing both
kiro-cli and Kiro Crew. So a work context needs kiro for **both** the home and the worker sessions, not as
an optional second worker, while other contexts on the same machine stay on Claude Code.

**Short answer.** kiro-cli can run baton. Its hooks, skills (the open `SKILL.md` format),
headless mode and session resume map closely onto what baton uses, so most of baton can reach
parity. The exceptions are plugin distribution, background subagents and in-session scheduling,
which degrade to the paths baton already has for `--inline`.

fermata is the expensive part. It reads Claude's hook payloads, JSONL transcripts and TUI
behaviour directly, so it is a Claude Code dashboard, not a baton dashboard. The fix (§4.1) is a
**baton state directory**. Each agent's hooks, translated by that agent's backend, plus baton's
own lifecycle skills write the state of active tasks there in a baton-defined format. That format
is the seam: fermata, and any other reader, just watches the directory. Since state format 2
(§4.1) baton also copies the tracker's and the forge's view of each task in, so a reader needs
nothing else, and calls baton's frontend command for anything it does.

**Kiro Crew is a competing orchestrator** (gateway, task runner, conductor) that drives kiro-cli
itself, so it sits at baton's layer, not under it. Because the employer provides it, it gets its
own evaluation (§5) rather than a flat no.

Following this repo's *interface first* rule, the first deliverable is an **agent seam with only
the `claude-code` backend behind it**, mirroring `tracker.sh`. The kiro backend lands second.

---

## 1. What kiro-cli and Kiro Crew are today

Sources were read through the docs at kiro.dev as of kiro-cli **3.8.1** (2026-12-01), on the V3
engine (the default since 3.0). Items marked *(unverified)* were not stated clearly in the docs,
and Phase 0 exists to settle them.

**Verified on this machine (2026-12-02, no login yet).** kiro-cli 3.8.1 is installed from the
Homebrew cask (`brew install --cask kiro-cli`, which links `/usr/local/bin/kiro-cli`). That makes
`brew` the install path for `baton:doctor` to offer on macOS. `--help` confirms these facts that
change the design:

- **There is a CLI installer:** `kiro-cli powers install <catalog name | local path>`, plus
  `uninstall`. A baton power built from the marketplace clone can therefore be installed by
  script. A power cannot carry hooks (verified in Phase 0, Appendix A); it carries skills and MCP
  only.
- **Workspace trust (V3).** The first launch in a folder asks "Trust this workspace?". Hooks,
  agents, MCP servers and workflows *from that folder* do not load until it is trusted.
  `--trust-workspace` skips the prompt for one launch without saving the decision. Every baton
  worktree is a new folder, so worker launches must pass `--trust-workspace`, and baton's hooks
  should be global (`~/.kiro/hooks`) rather than per repo.
- **The engine choice is implicit, so pin it.** Interactive defaults to v3, but a 2.0 user is
  asked to choose first. `--no-interactive` and piped stdin default to v2, unless
  `--trust-all-tools` is set. `--resume-id` of a v1 or v2 session stays on v2. `launch-argv` should
  always pass `--v3`.
- Flags confirmed: `chat [INPUT]` (first question, session stays interactive), `--agent`,
  `--model`, `--effort`, `-a/--trust-all-tools`, `--trust-tools`, `-r/--resume`, `--resume-id`,
  `-l/--list-sessions` (+ `--all-cwds`, `-f json`), `--sessions` dashboard,
  `--output-format stream-json` (the run's ACP events as JSON Lines), `--mode default|spec`,
  `--require-mcp-startup` (exit 3). There is no session-name or title flag, and no flag to
  pre-assign a session id.
- `kiro-cli crew` launches Kiro Crew and installs it if it is missing. `kirocrew` is also a
  Homebrew cask.

### kiro-cli

| Area | What it is | Notes for baton |
|---|---|---|
| Install | `curl -fsSL https://cli.kiro.dev/install \| bash`, a single binary | `baton:doctor` can check and install it |
| Auth | `kiro-cli login` (Builder ID, IAM Identity Center, GitHub, Google, external IdP); `--use-device-flow`; `KIRO_API_KEY` for CI (a stored login takes precedence) | Interactive login is a human step |
| Cost | Free (50 credits/mo) up to Power ($200, 10k credits); credits are shared with the IDE; Opus 5.5 costs 2.0× credits, Sonnet 5.5 1.3×, Haiku 5.5 0.06× | Metered per credit, unlike a Claude subscription |
| Models | Claude Opus/Sonnet/Haiku 5.5 and older, Fable (Enterprise, US), GPT-5.6, open-weight models, `Auto` | The same Claude models are available, so the model is not the difference |
| Interactive with a first prompt | `kiro-cli chat "run baton-resume"` stays interactive after the prompt | Direct equivalent of `claude "…"` |
| Headless | `kiro-cli chat --no-interactive "…"`, `--output-format stream-json`; exit codes 0/1/3 (MCP startup)/4 (agent unavailable) | Equivalent of `claude -p`, which baton doesn't use today |
| Permissions | `--trust-all-tools` (also approves hook confirmations), `--trust-tools=<patterns>`, `permissions.yaml`, `--sandbox` | `--trust-all-tools` is the analogue of `--dangerously-skip-permissions` |
| Sessions | Auto-saved as files under `~/.kiro/sessions/<cwd-hash>/` (Appendix A); `--resume` (newest in this directory), `--resume-id <uuid>`, `--list-sessions`; one process per session | No `--session-id` to pre-assign an id and no session-title flag (verified) |
| Custom agents | JSON in `.kiro/agents/` or `~/.kiro/agents/`: `prompt`, `tools`, `permissions`, `mcpServers`, `resources` (`file://`, `skill://`), `hooks`, `model`; chosen with `--agent <name>` | Markdown agent files are Claude-only |
| Hooks | `.kiro/hooks/*.json`, `~/.kiro/hooks/*.json` (V3), or inside an agent file. Events: `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Stop`, `SubagentStop`, `SessionEnd`, `PreCompact`/`PostCompact`, `PermissionRequest`. JSON on stdin (`hook_event_name`, `cwd`, `session_id`, `tool_name`, `tool_input`, …). SessionStart **stdout** is added to context. PreToolUse **exit 2 blocks** and returns stderr to the model | Close to Claude's. Context injection is plain stdout, not `hookSpecificOutput.additionalContext`. No `Notification` event |
| Skills | **Supports the open Agent Skills `SKILL.md` format.** `.kiro/skills/`, `~/.kiro/skills/`, and since 3.7.1 `~/.agents/skills/`. `name` must equal the folder name. Invoked by description match or `/<name>`. `$ARGUMENTS` is documented but was **not** substituted in v3 (Appendix A). Custom agents need `skill://` resources to see skills | No `plugin:skill` namespacing. Claude-only frontmatter (`allowed-tools`, `argument-hint`) is ignored (verified) |
| Instructions | `AGENTS.md` (global, root, subdirectories) and `.kiro/steering/*.md` with inclusion modes | `CLAUDE.md` is **not** read |
| Subagents | `subagent` tool (parallel, isolated context), any custom agent can be one; experimental `delegate` for background agents | No per-call model parameter. No background-completion notification like Claude's Agent tool |
| Distribution | "Powers" (Agent Plugins 1.0 `plugin.json`: skills + MCP). Install is via the IDE or a URL; a CLI install command is not clearly documented | **No equivalent of `claude plugins install/update` that carries hooks and agents** |
| Absent | Statusline, an ask-user modal tool, an in-session scheduler (`CronCreate`), plugin-root env var (`KIRO_HOME` only relocates `~/.kiro`) | Mostly good for baton: there is no modal picker to ban |

### Kiro Crew

Kiro Crew is real (announced 2026-08-04, Apache-2.0, `kirodotdev/kirocrew`). It is a
**persistent multi-agent workspace**: a local Gateway with a web dashboard (`localhost:5476`)
that drives agent sessions over the Agent Client Protocol, with kiro-cli as the default harness.
On top of that it has a Task Runner (decompose a spec, run, test, retry, checkpoint), a
**Conductor mode** where a no-edit conductor agent delegates to workers and accepts their
reports, persistent named bots, schedules and webhooks, and Slack/Discord/Telegram surfaces.
It is installed with `kirocrew setup` (also `kiro-cli crew`) and reads your `.kiro` steering,
skills and agents. A scripted prompt-in, result-out API (`kirocrew-client-py`, gateway APIs) is
mentioned but was not read. Practitioner reports put its token use well above plain kiro-cli
*(unverified)*.

---

## 2. Where maestro assumes Claude Code

Counted on `main` at `33385a8`. 73 files mention Claude (577 lines): about 45 in baton and about
25 in fermata.

| # | Coupling | Where | Size |
|---|---|---|---|
| C1 | **Plugin packaging and self-update.** `.claude-plugin/` manifests, `claude plugins marketplace/install/update`, the `align` step, CI's `claude plugins validate` | `session-start/SKILL.md:54-55`, `plugin-freshness.sh` (337 lines), `.github/workflows/validate.yml` | 1 script, 1 skill, CI |
| C2 | **Locating baton.** The cascade `CLAUDE_PLUGIN_ROOT` → dev clone → `installed_plugins.json` → plugin cache | 64 copies in 21 files (held equal by `test-entry-hop.sh`), plus `shell/baton.zsh:19-48` and `fermata/src/baton.rs:13-26` | ~70 sites, all the same |
| C3 | **Skill format and namespacing.** `allowed-tools` with Claude tool names in all 19 skills; `baton:<name>` cross-references in prose and in the SessionStart message | `baton/skills/*/SKILL.md`, `hooks/session-start-detect.sh:103` | 19 skills |
| C4 | **Claude tools in skill text.** `Agent` background dispatch with a task notification (cleanup-worktrees, requests). `ToolSearch` + `CronCreate/List/Delete` for the `sweep` startup task. `AskUserQuestion`, named only to ban it | `cleanup-worktrees/SKILL.md:42-110`, `requests/SKILL.md:61-121`, `session-start/SKILL.md:210-216`, `asking-questions.md` | 3 skills. The first two already have an `--inline` fallback |
| C5 | **Harness hooks.** `hooks.json` (SessionStart, PreToolUse with matcher `Bash`). SessionStart emits `hookSpecificOutput.additionalContext`, which is **the only way a worker learns to run `baton:resume`**. The foreign-worktree guard keys the session's own task off `CLAUDE_PROJECT_DIR` | `baton/hooks/*` | 3 scripts + tests |
| C6 | **Session launch.** `claude $CLAUDE_ARGS` for the plain-tmux worker. `claude [--dangerously-skip-permissions] "run baton:session-start"` for home. `handoff.dangerous` → `--dangerously-skip-permissions`. `{claude_args}` placeholder and `CLAUDE_ARGS` env | `start/SKILL.md:372-406`, `shell/baton.zsh:60-62`, schema | 2 build sites. `handoff.launcher` is already an argv seam |
| C7 | **Session listing.** `sessions.sh` with the `claude-code.sh` backend (`claude agents --json`) feeds the sweep | `scripts/sessions.sh`, `scripts/sessions/claude-code.sh` | **Already a seam**, but selected by env var, not config |
| C8 | **Cloud relay.** `CLAUDE_CODE_REMOTE`, `CLAUDE_CODE_*SESSION_ID`, home requests | `tracker-relay.sh`, `requests` skill | Claude-cloud-specific |
| C9 | **fermata.** Nine Claude hook events and their payloads. Claude's JSONL transcripts under `~/.claude/projects/<mangled cwd>/`. Subagent meta files. `claude --resume` relaunch. Process-name `claude` matching. tmux typing that depends on Claude's TUI (queueing, `C-u`, dialogs swallow keys) | `hook.rs`, `transcript.rs`, `history.rs`, `sessions.rs`, `delivery.rs`, `routing.rs`, `panes.rs`, `actions.rs` | ~230 Rust lines, the deepest coupling |
| C10 | **Docs and naming.** "Claude Code session title" in `naming`, README install steps, `CLAUDE.md` advice in `baton:configure` | many | Text only |

**Already agent-neutral:** the tracker seam, every git/worktree/PR/merge/branch script,
`task-identity.sh`, the config `hooks.*` (shell or natural language), `guidance.md`, the
`handoff.launcher` argv seam, fermata's `relaunch` template, and the plain-text question
convention. baton uses no model names and no `claude -p`.

---

## 3. Gap matrix: how far kiro-cli reaches

**Parity** means equivalent behaviour with a kiro backend. **Degraded** means it works, but
worse. **Gap** means no equivalent; it is off for kiro.

| Capability baton/fermata needs | Claude Code | kiro-cli | Verdict |
|---|---|---|---|
| Worker opens oriented to its task | SessionStart `additionalContext` | SessionStart stdout is added to context (verified); also a first prompt via `kiro-cli chat "…"`. **SessionStart does not fire on `--resume-id`** (verified) | **Parity** for a new session; a resumed one needs the first prompt or a UserPromptSubmit hook |
| Skills | `SKILL.md`, `/baton:x` | `SKILL.md`, `/baton-x`, name = folder | **Parity after a rename at install** |
| Skill frontmatter `allowed-tools` | enforced | ignored: a skill carrying it loads normally (verified) | Degraded, harmless |
| `$ARGUMENTS` in a skill | substituted | **not substituted** in v3, even for `/skill arg`; the argument arrives as separate text (verified) | **Degraded:** skills must read their argument from the prompt, not `$ARGUMENTS` |
| Block git branch creation in the primary clone, and foreign-worktree writes | PreToolUse, matcher `Bash`, exit 2 | PreToolUse; `tool_name` is `execute_bash`, the command is `tool_input.command`; exit 2 blocks and stderr reaches the model (verified) | **Parity** once the matcher and tool name are per agent |
| The session's launch directory, for the foreign-worktree guard | `CLAUDE_PROJECT_DIR` | `cwd` on stdin is the *current* directory, not the launch directory | **Parity** if baton exports its own `BATON_SESSION_DIR` at launch (neutral fix) |
| Unattended worker | `--dangerously-skip-permissions` | `--trust-all-tools` | **Parity** |
| Install and self-update | `claude plugins install/update` | `kiro-cli powers install <path>` installs a power's skills (copied); **a power cannot carry hooks**: the loader reads only skills and MCP config (verified in the source) | **Degraded:** a baton-owned installer from the marketplace clone (a power for skills, a global hooks file for hooks); `align` runs `git pull` + reinstall |
| Launch in a fresh worktree | no trust prompt with `--dangerously-skip-permissions` | "Trust this workspace?" on every new folder | **Parity** with `--trust-workspace` on every worker launch |
| Locate baton's scripts from a skill | `CLAUDE_PLUGIN_ROOT` / install record | none | **Degraded but solvable:** a neutral pointer file written by every installer |
| RUNNING vs INSTALLED freshness report | three versions, from the cache | skills are read from disk when invoked, so a running session sees an updated skill (verified); there is no version to report | Degraded: INSTALLED only, RUNNING equals INSTALLED |
| Background scan (cleanup, requests) | `Agent` tool + task notification | `subagent` runs in parallel but returns inline; `delegate` is experimental | **Degraded:** `--inline` |
| Recurring in-session sweep | `CronCreate` | none | **Gap:** sweep at session start only |
| Session listing for the sweep | `claude agents --json` | `--list-sessions -f json` (saved, per directory) has a `status` that read `idle` while the session was working (verified); a lease file per session names its process ID | Degraded: liveness from the lease's process ID; busy/idle from baton's own hooks (UserPromptSubmit, PreToolUse, Stop all fire with `session_id`) |
| Resume a session | `claude --resume <id>` | `kiro-cli chat --resume-id <id>` | **Parity** |
| Session title | Claude session title | no flag; kiro generates a title from the first prompt (verified) | Degraded: the tmux name still carries the task |
| Ask-user modal to ban | `AskUserQuestion` | none found | Parity (nothing to ban) |
| Project instructions | `CLAUDE.md` | `AGENTS.md`, steering | **Repo-level:** maestro's `CLAUDE.md` would need an `AGENTS.md` twin or symlink |
| Cloud sessions and relay | Claude cloud | `--cloud` exists, different model | **Gap:** relay stays Claude-only, gated by agent |
| fermata status from hooks | 9 events | No `Notification`; `PermissionRequest` is the nearest "waiting on you" signal. Payloads verified (Appendix A) | Degraded: "needs input" only from `PermissionRequest` |
| fermata transcripts | JSONL files | plain files: `~/.kiro/sessions/<hash>/<id>/messages.jsonl` + `session.json` (verified) | Out of the interface anyway (§8); readable if ever needed |
| fermata typing into the pane | Claude TUI semantics | tmux `send-keys` text + Enter while busy is queued as a **steering** message (verified) | **Parity**, with one difference: a steer can replace the rest of the current request |

---

## 4. Proposed design: an agent seam

The design mirrors `tracker.sh` deliberately, and it lands with only `claude-code` behind it.

```
  skills, scripts, hooks, shell/baton.zsh, fermata
          │
          │  agent.sh <verb> …                      ← the only thing callers use
          ▼
  scripts/agent.sh                                 ← dispatch on agent.type (default claude-code)
          ├─ scripts/agent/claude-code.sh           ← phase 1: today's behaviour, moved
          └─ scripts/agent/kiro.sh                  ← phase 2
```

**Config.** A new `agent:` block in `context.yaml`, validated by the schema (an enum of built
backends, so a typo fails validation just as `task_tracking.type` does):

```yaml
agent:
  type: claude-code          # claude-code | kiro
  worker_type: ""            # optional: a different agent for workers than for home (§6)
  kiro:                      # backend-owned settings, passed opaquely like BATON_TRACKER_CONFIG
    agent: ""                # --agent <name> for launched sessions
    engine: v3
```

`agent.sh` exports `BATON_AGENT_CONFIG` (the whole block) to the backend, and the dispatcher never
learns a backend's keys. `BATON_SESSIONS_TYPE` becomes a deprecated override of `agent.type` for
`sessions`.

**Verbs** (the contract goes in `references/agent.md`, as `tracker.md` does for the tracker):

| Verb | Returns | Replaces |
|---|---|---|
| `launch-argv --role home\|worker [--prompt P] [--unattended]` | JSON argv, so callers never splice strings | `claude $CLAUDE_ARGS` in `start` Step 8, `_baton_home_cmd` in `baton.zsh` |
| `resume-argv <session-id>` | JSON argv | `claude --resume` in fermata |
| `sessions` | the existing normalised `{id,name,cwd,status,waiting_for}` list, read from the state directory since 0.41.0 (§4.1, 4d) | `sessions.sh` (now the backend layer under it) |
| `install` / `update` | installs or refreshes baton into the agent; prints what changed | `claude plugins update` in `align` |
| `freshness` | the RUNNING/INSTALLED/LATEST report | `plugin-freshness.sh` (becomes the claude-code backend's) |
| `capabilities` | JSON: `background_agents`, `scheduler`, `hook_context_format` (`json`\|`stdout`), `shell_tool_names`, `modal_ask_tools`, `transcripts` | skills testing for tool names |
| `skill-ref <name>` | how to say "run skill X" to this agent (`baton:finish` vs `baton-finish`) | hard-coded `baton:` in the hook messages |

**Neutral changes that need no backend:**

1. **`BATON_SESSION_DIR`.** Every launch path exports the launch directory, and
   `guard-foreign-worktree.sh` reads `${BATON_SESSION_DIR:-$CLAUDE_PROJECT_DIR}`. This removes the
   guard's only hard dependency on Claude.
2. **`{agent_args}` / `AGENT_ARGS`.** Keep `{claude_args}` / `CLAUDE_ARGS` as aliases, because
   existing launchers (a tmuxinator project, say) read `claude_args=`. `handoff.dangerous` keeps its name
   and means "unattended" (mapped per backend).
3. **A neutral locate pointer.** An installer whose agent leaves no install record of its own
   writes `${XDG_CONFIG_HOME:-~/.config}/baton/root` → the active baton directory. The cascade
   gains that rung after the dev clone and above the two Claude rungs, so a machine moved off
   Claude Code is not held on a stale plugin cache. Claude's installer does **not** write it: a
   pointer it wrote would go stale on the first hand-run `claude plugins update` and then outrank
   the install record (built in K1; see `references/locating-baton.md`). It is held equal across
   every copy by `test-entry-hop.sh`, the same as now. A kiro install then finds its scripts
   without any plugin-root variable.
4. **Hook output through one emitter.** `session-start-detect.sh` takes `--format json|stdout`,
   given in each agent's hook registration, so one script serves both agents.

**What the kiro backend ships (Phase 2):**

- `install`: copy `baton/skills/<x>/` to `~/.kiro/skills/baton-<x>/`, setting `name: baton-<x>`
  and rewriting `baton:<y>` references to `baton-<y>`. Write `~/.kiro/hooks/baton.json` (V3
  global hooks: SessionStart → `session-start-detect.sh --format stdout`; PreToolUse on the shell
  tool → both guards). Write the locate pointer. Optionally write a `baton` custom agent whose
  `resources` include `skill://` for every baton skill, since custom agents don't see skills
  by default. Source: the marketplace clone, so `update` = `git pull` + `install`, idempotent.
- `launch-argv`: `kiro-cli chat --v3 --trust-workspace [--agent A] [--trust-all-tools] "<prompt>"`. The prompt is
  "run baton-resume" for a worker or "run baton-session-start" for home, as a belt-and-braces
  backup to the SessionStart hook.
- `resume-argv`: `kiro-cli chat --resume-id <id>`.
- `sessions`: live status from a status file kept by kiro hooks
  (SessionStart/UserPromptSubmit/Stop/SessionEnd). The alternative is `unknown` with the session
  list from `--list-sessions`.
- `capabilities`: `background_agents:false`, `scheduler:false`, `hook_context_format:stdout`.
- `baton:doctor`: the `kiro-cli` binary, `kiro-cli whoami`, and that the installed copy matches the
  clone's version.

**Skill text changes (Phase 1, agent-neutral):** `cleanup-worktrees`, `requests` and the `sweep`
task read `capabilities` and take their existing `--inline`/skip paths when the feature is
absent, instead of probing for tool names. Free-text "invoke `baton:x`" stays as it is: both
agents' models resolve it, and the kiro install rewrites the names anyway.

**Out of the seam on purpose:** the cloud relay stays Claude-only, gated by
`agent.type == claude-code`. The repo's own `CLAUDE.md` gets an `AGENTS.md` twin only if someone
develops maestro with kiro.

### 4.1 The baton state directory: what readers like fermata watch

*Script names in this section (`state-event.sh`, `state.sh write`) are the roles; §4.2 puts both
in the `baton-hook` binary.*

**Before this plan** (as written on 2026-12-02; 4e replaced all of it, see its status in §7). baton writes no session files at all: its only state is the tracker and the identity
carrier. fermata fills the gap itself, in two ways:

- **Its own session records.** It registers nine Claude Code hook events (`fermata/hooks/hooks.json`),
  and `fermata hook` writes `sessions/*.json` and `turns/*.json` from Claude's hook payloads.
- **Claude's own files under `~/.claude/projects/`, read directly** (`fermata/src/sessions.rs:101`).
  It uses them for the transcript viewer, recaps, turn records ("the transcript is the truth",
  `DESIGN.md:1048`), background-worker discovery via `subagents/*.meta.json`, worker reports, and
  confirming that a typed answer was received.

The two halves do different jobs. **The hooks give live state** (`fermata/src/hook.rs:255`):

| Event | What fermata does with it |
|---|---|
| SessionStart | Creates the record: tmux pane, the agent's PID, cwd/worktree, branch, `transcript_path`, `idle`. Retires an older record in the same pane or process (`/clear`, a replaced session) |
| UserPromptSubmit | `working`. Saves `last_prompt` (human-typed only), opens a turn record (transcript and its length), marks fermata's typed input as received |
| PreToolUse | Saves `last_tool` and a count. A dialog tool records the open question, and one in a task worktree is posed on the tracker with `decide`. Warns a home session whose `Agent` call names no task id |
| PermissionRequest | Saves what permission is being asked |
| Notification | Claude's notification types → `waiting`/`idle`, opens a dialog prompt |
| PostToolUse (`AskUserQuestion`) | Records the answer to the posed decision |
| Stop | `idle`, the last assistant message, and closes the turn record by re-scanning the transcript |
| SubagentStop / SessionEnd | Logs activity / archives the record to `closed/` |

**The transcripts give content:** turn boundaries and the tasks each turn wrote to, the viewer,
and background workers and their reports. Workers come only from `subagents/*.meta.json`, never
from a hook.

So fermata's hook layer is already a session-record system; it is just written against Claude's
payloads. Every one of those is a Claude Code format, so fermata has to be rewritten for each new
agent.
**The intent, as stated by the maintainer:** baton is the orchestrator. Its hooks write files
into a **baton data directory** that hold the state of active tasks in a baton-defined format,
and that format *is* the seam. Tools like fermata watch the directory and populate from its
contents. They never open an agent's files, and the only thing they call in baton is `frontend.sh` (4h).

**Proposed: the baton state directory.**

```
 Claude hooks.json ─┐                                ┌─ agent/claude-code.sh normalise
 ~/.kiro/hooks ─────┼─► baton/hooks/state-event.sh ───┤   (the only code that knows an
                    │        <event>                 └─ agent/kiro.sh normalise   agent's payloads)
 baton skills ──────┤   start · resume · pr · finish · cleanup (lifecycle facts)
                    ▼
   baton-hook state write|observe|refresh  ← the one writer: validates, writes atomically
                                           (proposed as `state.sh write`; landed in the binary, §4.2.
                                           `state.sh refresh` reads tracker + forge and hands them to it)
                    ▼
   ${XDG_STATE_HOME:-~/.local/state}/baton/contexts/<context>/   ← THE INTERFACE (references/state.md)
     tasks/<leaf>.json          current state of each active task
     sessions/<session>.json    each live session: home (no leaf) or worker (leaf)
     events/<leaf>.jsonl        append-only history: turns, questions, worker reports
     events/_home.jsonl         the same for home sessions
                    ▼
   readers: fermata, a statusline, a menu-bar app, anything — read and render, and call
            baton/scripts/frontend.sh for refresh, replies and resume
```

**The format is the contract.** It is documented in
[`references/state.md`](../baton/references/state.md) (4a, landed) the way `tracker.md` documents
the verb set; where this section and that file differ, the file wins. Contexts sit under
`contexts/` because `baton/hook/` already holds the `hooks/run` shim's markers. Every file carries a `schema` version, and fields are only ever added
within a version, the rule fermata's `/v1` API already follows. Writers write to a temporary
file and `rename` it, so a watcher never sees a half-written file. The `events/*.jsonl` files are
append-only, with one complete line per write.

- **`tasks/<leaf>.json`** is the file a reader mostly wants:
  - `leaf`, `kind`, `agent`, `repo`, `branch`, `worktree` (the local work, if any);
  - `tracker`, `decisions`, `branches` (each branch with its change request and checks) and
    `review`: the tracker's and the forge's view of the task, each dated (state format 2, below);
  - `workflow`: the **phase, ball and flags** defined in
    [the workflow state model](./workflow-state-model.md), together with the dated tracker,
    pull/merge request, git and session facts they were derived from;
  - `last_prompt`, `last_message`, `last_tool`, `last_activity`, `updated_at`.

  The exact fields are `references/state.md`'s. A task's sessions are not listed in its file: a
  session file names its `leaf`.
- **`sessions/<session>.json`**: `agent`, `session_id`, `role`, `leaf` (null for home), `pid`,
  `launch_dir`, the tmux target and pane, `status`, and timestamps. This file is what joins a pane
  to a task and lets a reader type into the right place.
- **`events/*.jsonl`** holds what a reader shows as history: each turn's prompt and final message,
  questions asked and answered, background-worker starts and reports, and lifecycle facts from
  the skills. With these, fermata's conversation and recap views need no transcript.
- **Removed when done.** `baton:cleanup-worktrees` deletes a removed task's files. A reader treats
  a vanished task file as "finished", not as an error.

**Two writers, one format.** Agent hooks report what the *session* is doing, and baton's
lifecycle skills report what the *task* is doing. Both go through one `state.sh write`, so a
reader can't tell, and doesn't need to know, which wrote a field. Each agent backend gains one
verb, `normalise <event>`. It reads that agent's hook payload on stdin and prints neutral events.
It is the only code that knows the agent. Both agents have SessionStart, UserPromptSubmit,
PreToolUse, PostToolUse, Stop, SubagentStop, SessionEnd and PermissionRequest. Kiro has no
`Notification` event, so a kiro `waiting` status comes from `PermissionRequest` and `Stop`.

**Where the tracker fits.** *Changed 2026-12-05 (state format 2, epic `jbh-bae6`); this
reverses the plan as first written, which mirrored nothing from the tracker and had readers join
the two by leaf id.* The tracker stays the durable, shared record and the only place a write
goes. **Baton owns it**: only baton reads or writes the tracker and the forge, and it copies what
a frontend shows into the directory, each part dated with when it was observed. Each task file
carries the task as the tracker holds it, its decisions, and its branches with their change
requests and checks (`references/state.md`). The copies are kept in step from both sides:
every `tracker.sh` write verb rewrites the task's record once the write succeeds (write-through),
and `state.sh refresh` rebuilds the files from the tracker and the forge after a tracker pull, at
session start, on each sweep and when a frontend asks. That is how writes made on other machines
arrive.

The first version's worry, that two copies of one fact drift, is answered by having one writer:
the copy is a projection baton owns, never edited by a reader, and every part says how old it is.
In exchange a reader needs no tracker, no forge tool and no network. It shows the last known
state and its age, and works whatever backend produced it.

**Transcripts are not part of the interface.** The event log carries each turn's prompt and final
message, which covers recaps and the conversation view. The full transcript (every tool call and
intermediate message) stays in the agent's own store. A session file may carry an opaque
`transcript: {format, path}` pointer, which a reader that understands that format may follow
(fermata's existing Claude JSONL viewer would). That is optional enrichment, never needed to
render the dashboard. Background workers become events from SubagentStop and the
`Agent`/`subagent` PreToolUse call, so the `subagents/*.meta.json` scan goes away.

**What fermata becomes.** fermata watches the state directory and reads nothing else: no
tracker, no forge (`tracker.sh`, `forge.sh`, `bd` and `gh` are all off limits to it, and a CI lint
fails on any of them in its source). For anything it does on the user's behalf it calls one small,
versioned baton command, `scripts/frontend.sh` (`references/frontend.md`): `refresh`, `reply`,
`note`, `decide`, `resolve`, `resume-argv`, `session-names`; it checks the interface version at
startup. It no longer registers harness hooks, owns session records, or opens `~/.claude`. Its live-state
code is mostly *moved*, not rewritten: `hook.rs`'s handlers become `state-event.sh` plus the
claude-code `normalise`. What stays agent-specific in fermata is typing into a pane (queueing
while busy, clearing the line, dialogs that swallow keys). The session file records the agent,
and per-agent delivery rules live in fermata, set up by experiment for kiro.

**The sweep and `agent.sh sessions`** read the same directory instead of `claude agents --json`.
That gives live status for both agents from one source, which closes kiro's "no live-status list"
gap as a side effect.

This is worth doing for Claude Code alone, since it makes fermata a baton dashboard instead of a
Claude Code one. It is large, so it is Phase 4: the format first, then writers, then fermata as a
reader.

---

### 4.2 One Rust binary for baton's hooks and state writes

Decided 2026-12-02: **baton's hooks move into a Rust binary**, and the work ships as **baton
1.0.0**. (Changed 2026-12-04: the `hooks.json` switch ships as 0.37.0; see *Versioning* below.)

**What the binary does.** One executable, `baton-hook` (the name is a placeholder), with a
subcommand per entry point:

| Subcommand | Replaces | Called by |
|---|---|---|
| `baton-hook <agent> session-start` | `hooks/session-start-detect.sh` (+ `--format json\|stdout`) | Claude `SessionStart`; kiro `SessionStart` and the first `UserPromptSubmit` (a resume fires only that) |
| `baton-hook <agent> pre-tool` | `guard-primary-clone.sh`, `guard-foreign-worktree.sh` | Claude `PreToolUse` (`Bash`); kiro `PreToolUse` (`execute_bash`) |
| `baton-hook <agent> event` | `state-event.sh` (planned, never written) + each backend's `normalise` | every other hook event |
| `baton-hook state write …` | `scripts/state.sh write` (planned, never written) | lifecycle skills (`start`, `resume`, `pr`, `finish`, `cleanup-worktrees`) |
| `baton-hook state derive …` | the derivation inside `scripts/workflow-state.sh`, which is now a thin wrapper over it | `baton:status`, the sweep, `state refresh` |

`<agent>` (`claude-code` or `kiro`) selects the input decoder, so per-agent hook payloads are
mapped in exactly one place, and the agent seam's `normalise` verb becomes "which decoder" rather
than a script per agent. The tracker seam stays in shell: skills keep calling `tracker.sh`, and
the binary never calls `bd`. Anything the binary needs from the tracker comes as arguments from
the skill that calls it.

**Why it is worth it here, beyond taste.**
- *Latency.* Hooks run on every prompt and tool call, under a timeout (Claude's 3s
  UserPromptSubmit timeout fired twice in this session for a slow hook). bash + jq + git
  subprocesses cost tens of milliseconds and more under load; a Rust binary starts in about a
  millisecond.
- *Correctness of the seam.* Atomic write-and-rename, schema versioning, rewrite-only-on-change,
  coalesced `last_activity` and the append-only transition log are fiddly in shell and
  straightforward with serde.
- *One definition of the format.* A shared `baton-state` library crate holds the state
  directory's types and the derivation ladder. `baton-hook` writes with it and fermata reads with
  it, so the writer and reader cannot drift. `references/state.md` stays the contract for any
  non-Rust reader.

**Layout.** A Cargo workspace at the repo root with three members:
- `baton-state`: a library with the types, the reader, the atomic writer and the derivation;
- `baton-hook`: the binary;
- `fermata`: unchanged, apart from depending on `baton-state`.

`fermata/hooks` (its own Claude session hooks) is retired in 4e, since `baton-hook` writes what
they wrote.

**Installing it.** The plugin's `hooks.json` calls a shell shim, `hooks/run`. The shim runs the
binary, `~/.cargo/bin/baton-hook` or the one on `PATH`, and passes the plugin's version.
- **Binary missing:** everything fails *open*: the guards allow the call and state events are
  skipped. The shim prints one line per session pointing at `baton:doctor`. Failing closed would
  block every shell command in every session the moment a plugin update lands ahead of the
  binary, and the guards are rails against mistakes, not a security boundary.
- **Version skew:** the binary refuses a plugin major version it doesn't support and says so once
  per session. `baton:doctor` checks for the binary and its version, and offers the install.

How the binary reaches a machine is open decision 7 (§8).

**Status (K2, `jbh-loe6.2`).** The workspace (`baton-state` a stub), `baton-hook session-start |
pre-tool` with both decoders, the `hooks/run` shim, `scripts/hook-binary.sh` and the
`baton:doctor` check have landed in 0.33.0. The binary calls the existing scripts for its slow
paths, so parity holds by construction; `scripts/test-hook-parity.sh` runs every hook test against
the shell hooks and the binary as both agents. `hooks.json` still runs the shell hooks: switching it
to `hooks/run` and deleting them is the K4 release (0.37.0). Still to verify on kiro in K4: that
`UserPromptSubmit` stdout reaches the model as `SessionStart`'s does.

**Status (4b + 4d, `jbh-ljp4.2`, baton 0.38.0).** `baton-state` holds the types, the atomic writer
(lock, rewrite only on change, `last_activity` coalesced to once a minute), the event-log appender,
the reader with an incremental cursor, removal and pruning, and `set_workflow`, which appends a
`transition` line when the derived position changes. `baton-hook claude-code event` is fermata's
session handling moved onto neutral events and registered on every Claude hook event; fermata's
tracker posing (`decide`), turn records and delivery receipts stay in fermata until 4e. `baton-hook
state write | remove | prune` is called from `start`, `resume`, `pr`, `finish` and
`cleanup-worktrees`. The derivation (`state derive`) followed in 0.39.0 (W1, `jbh-ljp4.4`).

**Status (4d readers, `jbh-ljp4.8`, baton 0.41.0).** `agent.sh sessions`, and so the sweep, read the
state directory through `baton-hook state sessions` (`baton_state::read::live_sessions`) for every
agent, instead of `claude agents --json`: a session is live while it isn't `ended` and its pid
runs. The output contract of `agent.sh sessions` and the sweep's lines are unchanged. kiro also
adds its live leases the directory doesn't know; since 4f's decoder writes kiro sessions, that
covers only a session started before the install. Without the binary, `sessions` fails rather than answering `[]`.

**Versioning: 1.0.0 planned, then dropped.** The release that *requires* the binary is the
breaking one: new install step, hooks re-registered, fermata's own hooks retired, and the state
directory replacing fermata's session records. That release is 1.0.0. Work before it lands on
`main` as ordinary 0.3x minors with no behaviour change, so `main` never waits on a long-lived
branch. The binary and the plugin are versioned together from 1.0.0 on (one number, checked by the shim).

Changed 2026-12-04, by the maintainer: **the switch ships as 0.37.0, a 0.x minor, not 1.0.0**, and
no 1.0.0 is scheduled. The binary and the plugin still share one number (the build checks it), but
the shim's refusal is per *major*, and every 0.x is major 0: a binary from another 0.x minor runs,
and `baton:doctor` reports it as a warning to reinstall rather than a failure.

## 5. Does Kiro Crew map onto baton's home/worker model?

**Conceptually yes, practically it is a rival rather than a backend.** Crew's Conductor mode
*is* baton's home session (a non-editing orchestrator delegating to workers and accepting their
reports), and its Task Runner is baton's start → resume → pr → finish loop. But Crew owns both
layers itself: its own task state rather than the tracker, its own workers and checkpointing
rather than git worktrees per leaf, and its own dashboard rather than fermata. Putting baton under
Crew would duplicate the orchestration. Putting Crew under baton would mean using it as a
`handoff.launcher` that hands one leaf to a Crew worker. That throws away what Crew is for, and
needs a scripted gateway API that hasn't been verified.

The employer provides Crew, so the question is real for the work context. There are three ways it
could relate to baton:

| Shape | What it means | Cost and risk |
|---|---|---|
| **A. baton on kiro-cli, Crew unused** | Home and workers are kiro-cli sessions in tmux, as with Claude today | Phases 1–2 only. Keeps the tracker, worktrees, gates and fermata |
| **B. Crew as baton's worker launcher** | `baton:start` hands a leaf to a Crew bot or task through the Gateway API, in the leaf's worktree; baton keeps the tracker, gates and finish | Feasible (Appendix A): `kirocrew chat --headless --cwd <worktree> --approval-mode trust --until-done --json` with documented exit codes. But the worker is headless and owned by Crew's gateway, a daemon that must be running; there is no interactive session in tmux. Medium |
| **C. Crew as the orchestrator, baton as skills** | Crew's conductor replaces the home session; baton's skills (installed into `.kiro`, which Crew reads) give its workers the tracker, worktree and PR discipline | baton's home flow (session-start, sweep, cleanup) and fermata lose their role. Largest change to how work is run |

Decided 2026-12-03: **only A for the moment.** The reasoning after Phase 0:
- A is the minimum that keeps the current workflow working when Claude Code goes away, and B
  needs A's kiro install anyway.
- B works without any change to Crew. It could become a second `handoff` mode ("headless worker
  through Crew") for tasks that need no conversation. That is a feature to add when someone
  asks, not part of the move.
- C duplicates baton rather than using it. Crew has its own task states (Task Runner:
  `pending → in_progress → reviewing → passed/failed`; the Conductor board: `working`,
  `testing`, `waiting`, `needs you`, `stuck`, `done`), its own work ledger, and its own
  worktrees on `crew/<slug>/<repo>` branches. Running baton's tracker and PR discipline inside
  that gives two sources of truth.
- If the employer's use of Crew turns out to be Conductor-centred, revisit C then, with the
  state model's vocabulary mapped onto Crew's board states.

---

## 6. Per-context or per-task agent choice

- **Per context (`agent.type`)** is the main axis and matches why a second agent is wanted at
  all: a work context moves to Kiro and the others don't. It also fits the isolation
  principle, since one context's agent never leaks into another's.
- **Home ≠ worker (`agent.worker_type`)** is cheap with the seam: the home session's agent runs
  `baton:start`, which calls `launch-argv` on the worker's backend. Recording the worker's agent in
  the identity carrier (a new `AGENT=` field written by `task-identity.sh`) lets `resume`,
  `cleanup`, the sweep and fermata know which backend owns a worktree, without guessing.
- **Per task** (a `baton:start --agent kiro` flag or an `agent:kiro` label) falls out of the
  carrier field at almost no cost. It should wait until per-context support has been used, though,
  so the verb set isn't shaped by a speculative case.

---

## 7. Phased tasks

Each phase is one or more beads. Phases 1 and 2 are the minimum to run a kiro worker.

### The deadline track (by 2026-12-11)

The phases below are in dependency order, not calendar order. With Claude Code leaving the work
machine at the end of the week of 2026-12-07, only what a kiro session needs to run baton's
workflow is on the deadline track. Everything else follows it.

| Track | What | Phases | Target |
|---|---|---|---|
| K1 | Agent seam, the minimum: `references/agent.md`, `agent.sh` + `agent/claude-code.sh` (`launch-argv`, `resume-argv`, `install`, `capabilities`), `{agent_args}`, `BATON_SESSION_DIR`, the locate pointer across every copy | 1a, 1c, 1d, 1e | 12-04 |
| K2 | `baton-hook`: the Cargo workspace (fermata moved in; `baton-state` as a stub), `session-start` and `pre-tool` at parity with the shell hooks, claude-code and kiro decoders, the `hooks/run` shim, the `baton:doctor` check | 4b (stub), 4c | 12-04, in parallel with K1 |
| K3 | kiro backend: `agent/kiro.sh` (launch, resume, capabilities, sessions from lease files), the installer (a power with the renamed skills, `~/.kiro/hooks/baton.json`, the pointer, the trust-all-tools acceptance check), skill text that works on kiro (no `$ARGUMENTS`, `baton-x` names, inline fallbacks for the `Agent` tool and `CronCreate`), `AGENTS.md` for maestro | 2a–2c | 12-08 |
| K4 | End to end on a scratch kiro context (home and worker); **release (0.37.0: `hooks.json` runs the binary)**; install on the work machine and move the work context | 2d, 2e | 12-09 to 12-10 |
| — | Buffer | | 12-11 |

**Status (K3, `jbh-loe6.3`, baton 0.34.0).** `agent/kiro.sh` is in: `launch-argv` (`chat --v3
--trust-workspace`, `--trust-all-tools` when unattended, `agent.kiro.agent`/`.model`, a first
prompt for both roles), `resume-argv`, `capabilities`, `skill-ref`, `sessions` (live leases, status
`unknown`), and two verbs added to the seam for both backends, `health` and `sessions`. The
installer builds the `baton` power from a primary clone (skills as `baton-<x>`, every `baton:<skill>`
rewritten, `references/` shipped so relative links resolve), writes `~/.kiro/hooks/baton.json`
running `hooks/run kiro …` and the locate pointer, and reports whether
`chat.disableTrustAllConfirmation` (the trust-all-tools "don't ask again") is set. `update` pulls a
clean default-branch clone and reinstalls; `align` runs it through the seam. Skills no longer use
`$ARGUMENTS`; cleanup-worktrees, requests and sweep read `capabilities`; `baton-hook`'s worker note
names `baton-resume` on kiro; `baton:doctor` prints the agent's `health`; `baton:configure` asks
for `agent.type`. maestro has `AGENTS.md` (a symlink to `CLAUDE.md`). A real `kiro-cli powers
install` accepted the power; skills loading in a live kiro session is for K4.

**Status (Phase 1 remainder, `jbh-ljp4.6`, baton 0.35.0).** 1b: the sweep lists sessions through
`agent.sh sessions`; `BATON_SESSIONS_TYPE` remains as an override, now honoured inside each
backend's `sessions` verb. 1f: `freshness` is on the seam for both backends, with `--format env`
rendered by `agent.sh`. `plugin-freshness.sh` moved to `scripts/freshness/claude-code.sh`; kiro
compares the installed power with the clone's origin default branch. `align` runs `update` then
`freshness` for every agent. 1g was done in K3. 1h: the CLAUDE.md rule, enforced by
`test-agent-calls.sh` (shell files, and fenced code in skills and references, for `claude` and
`kiro-cli`; fermata's Rust too since 4e).

**Status (K4, `jbh-loe6.4`, baton 0.37.0).** The release is in: `hooks.json` runs `hooks/run
claude-code session-start | pre-tool`, and the three shell hooks are deleted. The hook tests run
against the binary as Claude Code and as kiro (`test-baton-hook.sh`, renamed from
`test-hook-parity.sh`; the parity checks went with the shell hooks they compared against).
`baton:doctor` now fails on a missing binary for every install, not only kiro's. fermata's own
hooks are **not** retired in this release: that is 4e, after the deadline, so "The release that
requires the binary" below covers only the `hooks.json` half.

**2d passed (2026-12-04, kiro-cli 3.8.1, Free tier).** A scratch context (`agent.type: kiro`,
beads tracker, a private GitHub member repo), home and worker both kiro, installed from a clone of
the release branch into an isolated `KIRO_HOME`, in its own tmux server. Each step was run by the
kiro session through the installed `baton-<x>` skills: `session-start` (doctor and status), `start`
(worktree, carrier, a worker launched in tmux through `launch-argv`), `resume`, `pr` (PR opened),
`finish` after the merge (closed, `ready-for-worktree-delete`), and `cleanup-worktrees` from home
(inline, since kiro has no background agents: worktree and branch removed with no prompt). baton-hook
answered as kiro throughout: home and worker orientation arrived as hook context, and the
primary-clone guard blocked `checkout -b` in the member's primary clone. Two defects found and
fixed in the release:
- kiro silently drops a skill whose `description` is over 1024 characters (the Agent Skills
  limit). `baton-doctor`, `baton-finish` and `baton-cleanup-worktrees` were missing, and the
  doctor startup task fell back to an improvised check. The descriptions are shortened, and the
  installer refuses an overlong one.
- the primary-clone block told a kiro session to run `baton:start`; it now names `baton-start`.

Seen but not defects: `tmux switch-client` fails at the end of `start` when no client is attached
(a human always is); the locate chain's dev-clone rung (`~/code/maestro/baton`) is checked before
the install pointer, so a machine whose `~/code/maestro` is not the kiro install source runs that
clone's skills (the README installs from `~/code/maestro`, so the two agree; the test set
`CLAUDE_PLUGIN_ROOT` to point at the release clone). Still to do: moving the work context (2e).

**2d re-tested with fermata (2026-12-07, `jbh-o6ao`, baton 0.53.0, fermata 0.6.3, kiro-cli 3.8.1).**
Same shape as before: a scratch context (`agent.type: kiro`, a beads tracker, the private scratch
repo), home and worker both kiro, installed from a clone of the branch into an isolated
`KIRO_HOME`, in its own tmux server (`tmux -L`). `XDG_CONFIG_HOME`, `XDG_STATE_HOME`,
`BATON_REGISTRY`, `FERMATA_DATA_DIR` and `FERMATA_CACHE_DIR` pointed into the sandbox,
`CLAUDE_PLUGIN_ROOT` at the clone's baton and `BATON_HOOK_BIN` at a binary built from the branch;
`~/.kiro` and the real locate pointer were not touched. Every step passed through the installed
`baton-<x>` skills: `session-start` (align, doctor all green, cleanup inline, status), `start`
(task created, worktree, carrier, worker launched), `resume`, `pr` (PR opened), `finish` after the
merge (autonomous-safe: merged on green, closed, `ready-for-worktree-delete`), and
`cleanup-worktrees` from home (removed with no prompt, merge signal `pr`, branch deleted). `state.sh
refresh` succeeded (`refreshed`, no problems), with the PR's merged state in the task file.

fermata, pointed at the sandbox state: it listed the kiro home and worker sessions and the task;
a `tracker.sh decide` on the worker's task showed in Decisions; the answer picked there was
**held** while the worker was busy ("kiro would take it into its running turn") and typed in as
its own turn when the turn ended; `w` moved the tmux client to the worker's pane; reopening the
closed session from the closed list ran `kiro-cli chat --trust-workspace --resume-id <id>` with
the earlier context kept.

Fixed in the same PR:
- **4f, the kiro decoder, was never built**, so kiro sessions wrote no state and fermata showed
  none. `baton-hook kiro event` now decodes `UserPromptSubmit`, `SessionStart`, `PreToolUse`,
  `Stop` and `SessionEnd` (with its `reason`: `shutdown`, `other`), and the installer registers
  them. kiro's first prompt arrives before `SessionStart`, and a `--resume-id` fires no
  `SessionStart`, so for kiro a prompt to a new session, or to one that ended or whose process is
  gone, opens it (`session-start`, `resumed: true` for the second), and the late `SessionStart`
  changes nothing. `PermissionRequest` is not registered: kiro fires it under `--trust-all-tools`
  too. `PostToolUse` is not registered: baton reads it only for dialog tools, and kiro has none.
  Seen live: the session's pid is the lease's (kiro's node server), which reaches the tmux pane
  within three ancestors, so fermata finds the pane by pid.
- **fermata reported "reply failed: bash timed out after 20s"** for an answer that had been
  recorded. On a loaded machine (load average 7–9) a `frontend.sh reply` passed 20 s, and the
  kill came after the tracker write had landed. The writing verbs (`reply`, `note`, `decide`,
  `resolve`) now get 60 s. The same error is in the log from the real `jbh` context that morning.

Seen but not defects: under that load every process start was slow (`git rev-parse` 1.7 s, the
context resolver 7.5 s), so turns took minutes; the worker improvised `echo "$BEAD" | jq` once,
which zsh's `echo` broke on, and recovered (the skill text uses `jq <<<`); the worker found the
answered decision in the tracker during `baton-resume` and resolved it before fermata's typed copy
arrived, so the typed copy found nothing to do; `resume-argv` adds no `--trust-all-tools`, as
claude-code's adds no `--dangerously-skip-permissions` (a reopen is attended); with
`XDG_CONFIG_HOME` moved, `gh` read a stale `hosts.yml` token, so the sandbox exported `GH_TOKEN`;
the kiro installer stages the power under `XDG_DATA_HOME`, which a sandbox has to move too.

Check early, on the work machine, by 12-07: `kiro-cli login` with the employer's account, a
Rust 1.91+ toolchain (or say so, and K2 ships prebuilt binaries instead), and that
`~/.kiro/hooks` are not disabled by an organisation policy.

**After the deadline:** the state directory and fermata as its reader (4a, 4d–4g), the rest of
Phase 1 (1b, 1f–1h), the workflow state model (W1–W5), and Phase 3. (4f landed in baton 0.53.0:
kiro sessions now write the state directory, and fermata shows them.)

**Phase 0: hands-on spike (needs the maintainer: account and login).** kiro-cli is already installed
(the Homebrew cask, 3.8.1). Run `kiro-cli login`, then settle every *(unverified)* item above. In
particular:
- whether a power can carry hooks, and whether `powers install <path>` takes a skills folder as-is;
- whether global `~/.kiro/hooks` load in an untrusted folder, or need `--trust-workspace`;
- the PreToolUse stdin and the shell tool's name;
- that SessionStart stdout injection works with `chat "prompt"`;
- whether skills in `~/.kiro/skills` load with Claude-only frontmatter present;
- whether a live session picks up reinstalled skills;
- tmux `send-keys` behaviour while the TUI is busy;
- where sessions and transcripts are stored, and in what format;
- whether a hook status file can give live status;
- whether `--resume-id` combines with a first prompt;
- **Crew:** install through `kiro-cli crew`, check that it sees kiro-installed skills, and read
  the Gateway API (§5, shapes B and C).

Output: a findings appendix in this doc, and a choice between A, B and C for Crew.

**Phase 1: the seam, claude-code only, no behaviour change.**
- 1a `references/agent.md` contract + `scripts/agent.sh` dispatcher + `agent/claude-code.sh`; the
  `agent` schema block; tests modelled on `test-tracker.sh`.
- 1b Move `sessions.sh` behind `agent.sh sessions`; the env var becomes an override.
- 1c Launch paths through `launch-argv`: `start` Step 8 and `baton.zsh`. `BATON_SESSION_DIR`
  exported. `{agent_args}` with the `{claude_args}` alias.
- 1d Guard reads `BATON_SESSION_DIR`. `session-start-detect.sh --format`.
- 1e Locate pointer rung across all 64 copies, `baton.zsh` and fermata's `baton.rs`;
  `test-entry-hop.sh` updated.
- 1f `align` calls `agent.sh update` + `freshness`; `plugin-freshness.sh` becomes the backend's.
- 1g `cleanup-worktrees`, `requests` and `sweep` consult `capabilities`.
- 1h A CLAUDE.md rule: no skill or script calls `claude` directly (as for `bd`), with a test.

**Phase 2: kiro backend for baton.**
- 2a `agent/kiro.sh`: launch, resume, capabilities, sessions.
- 2b The installer: skill copy and rename, hooks file, pointer, optional `baton` custom agent,
  idempotent `update`.
- 2c `baton:doctor` checks for kiro; `baton:configure` asks for the agent type.
- 2d End-to-end on a scratch context with home and workers both on kiro: the work context's shape.
- 2e Move the work context (`agent.type: kiro`) once 2d passes.

**Phase 3: mixed and per-task (low priority).** `agent.worker_type`, the `AGENT=` carrier field,
and readers (resume, cleanup, sweep) honouring it. The work context is all kiro, so this is only
needed if someone wants a mix. Per-task override only if asked for.

**Phase 4: the state directory and the hook binary, then fermata as a reader (§4.1, §4.2).**
- 4a **The format first:** `references/state.md` (layout, the task, session and event schemas,
  versioning, atomic writes, removal). No writer or reader yet: the interface lands on its own,
  per *interface first*.
- 4b **The workspace and the library:** the root Cargo workspace; `baton-state` with the types,
  atomic writer, reader and tests against `references/state.md`; fermata moved into the
  workspace with no behaviour change.
- 4c **`baton-hook`, parity first:** `session-start` and `pre-tool` ported from the three shell
  hooks, with the existing hook tests run against both until they agree. The `hooks/run` shim,
  `baton:doctor` check and install path (decision 7). The shell hooks are deleted in the same
  release that switches `hooks.json`.
- 4d Writers: `baton-hook claude-code event` (fermata's `hook.rs` handlers moved here) and
  `baton-hook state write` from the lifecycle skills. `agent.sh sessions` and the sweep read the
  directory.
- 4e fermata as a reader through `baton-state`: retire `fermata/hooks`, its session records, the
  subagent scan and every `~/.claude` path except the optional transcript pointer; relaunch
  through `resume-argv`. `DESIGN.md` first, per fermata's rule.
- 4f The kiro decoder (`baton-hook kiro …`) from Appendix A, registered in `~/.kiro/hooks`.
- 4g fermata typing into panes: per-agent delivery rules. For kiro, a reply typed into a busy
  pane steers the current turn (Appendix A), so fermata waits for `idle` before sending.
- 4h Baton owns the tracker (epic `jbh-bae6`): state format 2 copies each task's tracker record,
  decisions and branches into its task file; `tracker.sh` writes through to it; `state.sh
  refresh` projects the tracker and the forge into it; `frontend.sh` is the only baton surface a
  frontend calls; fermata drops every tracker and forge read; the sweep and `agent.sh sessions`
  read the same records. A full cutover from schema 1, with no dual readers.

**Status (4e and 4g, `jbh-ljp4.3`, fermata 0.4.0, baton 0.40.0).** Done. fermata watches the state
directory and reads it through `baton-state` (`fermata/src/state.rs`). `fermata/hooks` is
deleted: the plugin is an empty shell at 0.4.0 whose description says to uninstall it, and
`fermata hook` is a no-op. fermata keeps no session records: names live in its own
`names.json`, and closed sessions are the state directory's ended or dead ones. The jobs its
hooks did (delivery receipts, answers to mirrored questions, turn records, posing a task
session's question) now run from the event logs, from a saved offset per log. Workers come from
`worker-start`/`worker-stop` events, so the `subagents/*.meta.json` scan is gone; a transcript
is read only through a session's pointer (or its workers' files beside it). Relaunch runs
`agent.sh resume-argv`, and `test-agent-calls.sh` now checks fermata's Rust. Delivery: Claude
Code queues text typed while it works and takes `C-u`; kiro, and any agent with no row yet, is
held until idle and never sent `C-u` (whether `C-u` is safe in kiro is unverified, so it is not
used). Verified live with kiro in the 2d re-test (below).

**Status (4f, `jbh-o6ao`, baton 0.53.0).** Done, found missing by the 2d re-test. See *2d
re-tested with fermata* above for what the decoder reads and why a prompt opens a kiro session.

**Status (4h, epic `jbh-bae6`, baton 0.51.0, fermata 0.6.0).** Done. State format 2 replaced 1
with no dual readers (`references/state.md`). `tracker.sh`'s write verbs run `baton-hook state
observe` after they succeed; `scripts/state.sh refresh` projects the tracker and the forge into
the task files and `context.json`, including a `review` part (the verdict of `pr-review.sh
rank`) for a review task; `scripts/frontend.sh` (`references/frontend.md`, interface 1) is the
only surface a frontend calls. fermata reads only the files (`fermata/src/state.rs`,
`core.rs`) and acts through `fermata/src/baton.rs`; `test-fermata-frontend.sh` fails on any
tracker, forge or agent call in its source. The sweep and `agent.sh sessions` read the same
records.

**The release that requires the binary** switches `hooks.json` to it (4c): 0.37.0, in K4 (planned
as 1.0.0; see *Versioning* in §4.2). Retiring fermata's hooks (4e) was planned for it too, but
moved after the deadline (see the K4 status above). 4a and 4b can start right away and need nothing from Phase 1.

**Not planned:** kiro cloud sessions or the relay; Crew shapes B and C (§5);
and porting the user's global `~/.claude` setup (personal skills, memory,
settings) to `~/.kiro`. That last one belongs to the user's own config repo, not maestro, but the
work machine will need it.

---

## 8. Open decisions for the maintainer

Answered 2026-12-02: **why kiro.** The employer is moving off Claude Code to Kiro and provides
both kiro-cli and Crew. That makes Phases 0–2 needed work for the work context, not optionality.

Answered 2026-12-02: **Phase 0 account.** A personal Free account (Builder ID) on this machine.
The spike ran on it; findings are in Appendix A. Confirming on the employer's account remains a
check for the work machine, not a blocker.

Answered 2026-12-03: **Crew shape: only A for the moment.** baton runs kiro-cli directly; Crew
is unused. B and C are not planned; either can be reopened later with the Appendix A findings.

Answered 2026-12-02: **a well-defined workflow state set**, taking tracker and pull/merge request
status into account, with PRs optional. That is designed in
[`workflow-state-model.md`](./workflow-state-model.md), which defines the `workflow` field of
`tasks/<leaf>.json`.

Answered 2026-12-02: **fermata reads only baton.** baton hooks write the state of active tasks
into a baton data directory in a baton-defined format (the seam), and tools like fermata watch it
(§4.1).

Answered 2026-12-02: **transcripts stay out of the interface.** Events carry each turn's prompt
and final message; a session may carry an opaque `transcript: {format, path}` pointer.

4. **Tracker facts in the directory?** Superseded twice. First by the workflow state model (the
   facts the phase is derived from are stored as dated inputs beside it), then by state format 2
   (4h): each active task's whole tracker record, decisions and branches are copied in, dated, so
   a reader needs no tracker.
5. **Home and worker on different agents?** Recommended: design for it in Phase 1 (`launch-argv
   --role`), but build Phase 3 only if asked, since the work context is all kiro.

Answered 2026-12-03: **timing.** Claude Code goes away at work at the end of the week of
2026-12-07, so the kiro path is scheduled for 2026-12-11 (§7, "The deadline track").

Answered 2026-12-03: **installing the hook binary:** `cargo install --locked --git …
baton-hook`, as fermata is installed; `baton:doctor` offers it. Prebuilt release binaries only if
the work machine can't have a Rust toolchain.

---

## Appendix A: Phase 0 findings (2026-12-02, kiro-cli 3.8.1, Free tier)

Run in a scratch git repo with temporary global hooks (`~/.kiro/hooks/*.json`, every event,
logging stdin), a global skill carrying Claude-only frontmatter, and a local power. Headless runs
used `--output-format stream-json`; interactive runs used a detached tmux session. Everything was
removed afterwards. The whole spike cost under 0.2 credits (claude-haiku-4.5 at 0.40×; the
cheapest model, qwen3-coder-next, invented tool output instead of calling tools, so it is not
usable for tests that need tools).

**Hooks**
- Standalone V3 hook files in `~/.kiro/hooks/` load **in an untrusted folder, without
  `--trust-workspace`**, both headless and interactive. Global hooks are the right home for
  baton's hooks.
- Shape: `{"version":"v1","hooks":[{"name","trigger","matcher"?,"action":{"type":"command","command"},"timeout"?}]}`.
- Every hook's stdin carries `session_id` (`sess_<uuid>`), `hook_event_name` and `cwd`; the env
  carries `KIRO_SESSION_ID`. Per event:
  - `UserPromptSubmit`: `prompt`. It fires **before** `SessionStart` on the first turn.
  - `SessionStart`: nothing else. Its stdout reaches the model (the marker was quoted back). It
    **does not fire** on `--resume-id`.
  - `PreToolUse`: `tool_name`, `tool_input`. The shell tool is `execute_bash` with
    `tool_input.command` (plus `description`, `cwd`, `run_in_background`, `timeout`). Exit 2
    blocked the call and the stderr text reached the model.
  - `PostToolUse`: adds `tool_response` (a string such as `"Output:\n…\nExit Code: 0"`).
  - `PermissionRequest`: fires even under `--trust-all-tools`, with
    `permission: {capability, resource, command}`. For a skill the capability is `skill`.
  - `Stop`: nothing else. `SessionEnd` fires on `/quit`.
- Loading a skill is a tool call, `disclose_context` with `{"name": …}`, so hooks see it.

**Skills and powers**
- A skill in `~/.kiro/skills/<name>/SKILL.md` with `allowed-tools` and `argument-hint` in its
  frontmatter loads and runs; the extra keys are ignored.
- `$ARGUMENTS` is **not substituted**, even for `/spike-skill xyz-arg`. The argument reaches the
  model as separate text. baton's skills that read `$ARGUMENTS` need wording that also works
  when it is left literal.
- A running session sees an edited skill on its next invocation; nothing is cached.
- A power needs `"$schema": "https://agent-plugins.org/schemas/1.<minor>.<patch>/plugin.schema.json"`
  in `plugin.json` (without it the power installs but is skipped with a warning in
  `~/.kiro/logs/*/powers.log`). Allowed manifest keys: `$schema, name, displayName, version,
  description, author, homepage, repository, license, keywords, extensions`. `powers install
  <path>` copies the folder to `~/.kiro/powers/installed/<name>/`.
- **A power cannot carry hooks.** The loader returns only skills and MCP config (seen in the
  bundled agent source), and a `hooks/` folder in a power was copied but never ran. baton's kiro
  installer is therefore two parts: a power (skills) and `~/.kiro/hooks/baton.json` (hooks).
- `${PLUGIN_ROOT}` and `${PLUGIN_DATA}` are substituted in a power's MCP config only, so they are
  no help for locating baton's scripts from a skill: the locate pointer (§4) stays necessary.

**Sessions**
- Stored as plain files: `~/.kiro/sessions/<cwd-hash>/<session-id>/session.json` (title, model,
  workspace paths, created/modified times) and `messages.jsonl` (`{id, payload, timestamp}` per
  line), with an index in `~/.kiro/session-index/<cwd-hash>.jsonl`.
- `~/.kiro/session-leases/<session-id>.lease` holds `{pid, parentPid, hostId, acquiredAt,
  clientName}`. It stays after the process exits, so liveness is "is that pid alive".
- `kiro-cli chat --list-sessions -f json` lists id, title, `updatedAt` and a `status` that read
  `idle` **while the session was busy**. It is not a live status. baton's own hooks are: they
  fire on prompt, tool use and stop with the session id.
- `--resume-id <id> "prompt"` continues the session (same id, earlier context kept) and runs the
  prompt.
- There is no title flag; kiro titles a session from its first prompt.

**Interactive TUI under tmux**
- `--trust-all-tools` interactive shows a risk warning with "No, exit" preselected on **every**
  launch, unless "Yes, and don't ask again" was chosen once. A worker launch is unattended, so the
  maintainer chooses "don't ask again" once per machine, or `baton:doctor` checks for it.
- `--trust-workspace` suppressed the trust prompt as documented.
- Text typed with `send-keys` plus Enter while the agent is busy is queued ("1 message queued")
  and delivered as a **steering** message. In the test the session answered the queued message
  and dropped the rest of the original request. For fermata this means a reply typed into a busy
  pane is not lost, but it redirects the current turn instead of waiting for it to end.

**Kiro Crew 0.14.1** (installed with `brew install --cask kirocrew`; read from the bundled
source, not run, so no gateway was started and no credits were spent)
- CLI: `kirocrew` lives inside `KiroCrew.app` (`Contents/Resources/backend-dist/…/bin/kirocrew`,
  a Python 3.12 package) and is not on `PATH` until `kirocrew setup`. The first run waits on a
  macOS security dialog; after that, `--help` takes about 4 seconds. The headless flags below
  were confirmed against `kirocrew chat --help`.
- Agents run as `kiro-cli acp --agent <name>`, using the installed kiro-cli. User hook files in
  `~/.kiro/hooks` are recognised (gated by `capabilities.script_hooks`), and skills come from
  the skills directory and a trusted project's `.kiro/skills`. So a kiro install of baton would
  reach Crew's workers.
- Scripted use: `kirocrew chat --headless --cwd DIR --approval-mode trust --until-done --json`
  (`--message-file`, `--timeout`, `--budget`). Exit codes: 0 done, 1 error, 3 asked a person,
  4 timeout, 5 budget, 6 not signed in, 7 sandbox refused, 8 no gateway, 9 incomplete. Under it
  is a local HTTP gateway on port 5476, authenticated by a secret file in `~/.kiro/crew/`, plus a
  `POST /api/spawn {task, cwd, isolate}` route with long-polling. There is no outbound event
  stream; polling is the supported route.
- Needs the gateway running (`kirocrew service install` makes it a LaunchAgent). Spawned agents'
  `cwd` must be under configured allowed roots. Without trust mode, any tool approval ends a
  headless run with exit 3.
- Crew's data lives in `~/.kiro/crew`; its chat transcripts are under `~/.kiro/sessions/cli`.

**Effect on the plan**
- Phase 2's installer: power for skills plus a global hooks file; the locate pointer is required.
- `normalise` maps kiro events: `UserPromptSubmit`→prompt, `PreToolUse`/`PostToolUse`→tool,
  `Stop`→idle, `PermissionRequest`→needs-input, `SessionEnd`→ended. Session start is detected
  from the first `UserPromptSubmit` as well as `SessionStart`, since a resume fires only the
  former.
- `sessions` for kiro: the lease files for liveness and baton's state directory for busy/idle.
- Skills: no `$ARGUMENTS` reliance; the `baton:x` → `baton-x` rename at install stands.

