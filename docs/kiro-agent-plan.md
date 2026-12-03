# Plan: kiro-cli (and Kiro Crew) as agent options in maestro

Task `jbh-q700`. Status: **plan only, nothing implemented.** Written 2026-12-02.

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
is the seam: fermata, and any other reader, just watches the directory, and reads the tracker for
durable facts.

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
  script. Whether a power can carry hooks is still *(unverified)*; the docs list only skills and
  MCP.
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
| Sessions | Auto-saved to a local database under `~/.kiro/`, keyed by directory; `--resume` (newest in this directory), `--resume-id <uuid>`, `--list-sessions`; one process per session | No `--session-id` to pre-assign an id and no session-title flag *(unverified)* |
| Custom agents | JSON in `.kiro/agents/` or `~/.kiro/agents/`: `prompt`, `tools`, `permissions`, `mcpServers`, `resources` (`file://`, `skill://`), `hooks`, `model`; chosen with `--agent <name>` | Markdown agent files are Claude-only |
| Hooks | `.kiro/hooks/*.json`, `~/.kiro/hooks/*.json` (V3), or inside an agent file. Events: `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Stop`, `SubagentStop`, `SessionEnd`, `PreCompact`/`PostCompact`, `PermissionRequest`. JSON on stdin (`hook_event_name`, `cwd`, `session_id`, `tool_name`, `tool_input`, …). SessionStart **stdout** is added to context. PreToolUse **exit 2 blocks** and returns stderr to the model | Close to Claude's. Context injection is plain stdout, not `hookSpecificOutput.additionalContext`. No `Notification` event |
| Skills | **Supports the open Agent Skills `SKILL.md` format.** `.kiro/skills/`, `~/.kiro/skills/`, and since 3.7.1 `~/.agents/skills/`. `name` must equal the folder name. Invoked by description match or `/<name>`. `$ARGUMENTS` works in the CLI. Custom agents need `skill://` resources to see skills | No `plugin:skill` namespacing. Claude-only frontmatter (`allowed-tools`, `argument-hint`) is probably ignored *(unverified)* |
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
| Worker opens oriented to its task | SessionStart `additionalContext` | SessionStart stdout is added to context; also a first prompt via `kiro-cli chat "…"` | **Parity** (use both) |
| Skills | `SKILL.md`, `/baton:x` | `SKILL.md`, `/baton-x`, name = folder | **Parity after a rename at install** |
| Skill frontmatter `allowed-tools` | enforced | probably ignored *(unverified)* | Degraded, harmless |
| Block git branch creation in the primary clone, and foreign-worktree writes | PreToolUse, matcher `Bash`, exit 2 | PreToolUse, exit 2 blocks; the shell tool's name differs (`shell`/`execute_bash`) *(unverified)* | **Parity** once the matcher and tool name are per agent |
| The session's launch directory, for the foreign-worktree guard | `CLAUDE_PROJECT_DIR` | `cwd` on stdin is the *current* directory, not the launch directory | **Parity** if baton exports its own `BATON_SESSION_DIR` at launch (neutral fix) |
| Unattended worker | `--dangerously-skip-permissions` | `--trust-all-tools` | **Parity** |
| Install and self-update | `claude plugins install/update` | `kiro-cli powers install <path>` for skills (hooks probably not) | **Degraded:** a baton-owned installer from the marketplace clone (a power for skills, a global hooks file for hooks); `align` runs `git pull` + reinstall |
| Launch in a fresh worktree | no trust prompt with `--dangerously-skip-permissions` | "Trust this workspace?" on every new folder | **Parity** with `--trust-workspace` on every worker launch |
| Locate baton's scripts from a skill | `CLAUDE_PLUGIN_ROOT` / install record | none | **Degraded but solvable:** a neutral pointer file written by every installer |
| RUNNING vs INSTALLED freshness report | three versions, from the cache | skills are copied files; whether a live session rereads them is unknown | Degraded *(unverified)* |
| Background scan (cleanup, requests) | `Agent` tool + task notification | `subagent` runs in parallel but returns inline; `delegate` is experimental | **Degraded:** `--inline` |
| Recurring in-session sweep | `CronCreate` | none | **Gap:** sweep at session start only |
| Session listing for the sweep | `claude agents --json` | `--list-sessions` (saved, per directory); no live-status list *(unverified)* | Degraded: status `unknown` unless a hook keeps a status file |
| Resume a session | `claude --resume <id>` | `kiro-cli chat --resume-id <id>` | **Parity** |
| Session title | Claude session title | no flag *(unverified)* | Degraded: the tmux name still carries the task |
| Ask-user modal to ban | `AskUserQuestion` | none found | Parity (nothing to ban) |
| Project instructions | `CLAUDE.md` | `AGENTS.md`, steering | **Repo-level:** maestro's `CLAUDE.md` would need an `AGENTS.md` twin or symlink |
| Cloud sessions and relay | Claude cloud | `--cloud` exists, different model | **Gap:** relay stays Claude-only, gated by agent |
| fermata status from hooks | 9 events | 8 of 9 events exist (no `Notification`); stdin schemas partly documented | Degraded, needs Phase 0 |
| fermata transcripts | JSONL files | local database; `/chat save` zip | **Gap** until a reader exists for kiro's store |
| fermata typing into the pane | Claude TUI semantics | different TUI (`--tui`/`--classic`) | Unknown: experiment needed |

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
| `sessions` | the existing normalised `{id,name,cwd,status,waiting_for}` list; from Phase 4 it reads the state directory (§4.1) | `sessions.sh` (kept as a thin alias) |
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
3. **A neutral locate pointer.** Every installer (Claude's included) writes
   `${XDG_CONFIG_HOME:-~/.config}/baton/root` → the active baton directory. The cascade gains that
   rung after `CLAUDE_PLUGIN_ROOT`. It is held equal across all 64 copies by `test-entry-hop.sh`,
   the same as now. A kiro install then finds its scripts without any plugin-root variable.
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

**Today.** baton writes no session files at all: its only state is the tracker and the identity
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
contents. They never open an agent's files, and they never call into baton to do it.

**Proposed: the baton state directory.**

```
 Claude hooks.json ─┐                                ┌─ agent/claude-code.sh normalise
 ~/.kiro/hooks ─────┼─► baton/hooks/state-event.sh ───┤   (the only code that knows an
                    │        <event>                 └─ agent/kiro.sh normalise   agent's payloads)
 baton skills ──────┤   start · resume · pr · finish · cleanup (lifecycle facts)
                    ▼
   baton/scripts/state.sh write …        ← the one writer: validates, writes atomically
                    ▼
   ${XDG_STATE_HOME:-~/.local/state}/baton/<context>/      ← THE INTERFACE (references/state.md)
     tasks/<leaf>.json          current state of each active task
     sessions/<session>.json    each live session: home (no leaf) or worker (leaf)
     events/<leaf|home>.jsonl   append-only history: turns, questions, worker reports
                    ▼
   readers: fermata, a statusline, a menu-bar app, anything — watch and render
```

**The format is the contract.** It is documented in `references/state.md` the way `tracker.md`
documents the verb set. Every file carries a `schema` version, and fields are only ever added
within a version, the rule fermata's `/v1` API already follows. Writers write to a temporary
file and `rename` it, so a watcher never sees a half-written file. The `events/*.jsonl` files are
append-only, with one complete line per write.

- **`tasks/<leaf>.json`** is the file a reader mostly wants:
  - `leaf`, `title`, `driver`, `branch`, `worktree`, `agent`;
  - `workflow`: the **phase, ball and flags** defined in
    [the workflow state model](./workflow-state-model.md), together with the dated tracker,
    pull/merge request, git and session facts they were derived from;
  - the `sessions` attached to the task;
  - `last_prompt`, `last_message`, `last_tool`, `updated_at`;
  - the PR number once `baton:pr` has opened one.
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

**Where the tracker fits.** The tracker stays the durable, shared record: the task's
description, declared state, decisions and notes. The state directory is **machine-local and
live**: who is working on what right now, in which pane, waiting on what. Nothing in the tracker
is mirrored into the directory, because two copies of one fact drift. A reader joins the two by
leaf id: fermata keeps reading the tracker through `tracker.sh`, and watches the directory for
everything live.

**Transcripts are not part of the interface.** The event log carries each turn's prompt and final
message, which covers recaps and the conversation view. The full transcript (every tool call and
intermediate message) stays in the agent's own store. A session file may carry an opaque
`transcript: {format, path}` pointer, which a reader that understands that format may follow
(fermata's existing Claude JSONL viewer would). That is optional enrichment, never needed to
render the dashboard. Background workers become events from SubagentStop and the
`Agent`/`subagent` PreToolUse call, so the `subagents/*.meta.json` scan goes away.

**What fermata becomes.** fermata reads the tracker (as now) and watches the state directory. It
no longer registers harness hooks, owns session records, or opens `~/.claude`. Its live-state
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
| **B. Crew as baton's worker launcher** | `baton:start` hands a leaf to a Crew bot or task through the Gateway API, in the leaf's worktree; baton keeps the tracker, gates and finish | Needs a scripted Gateway API (mentioned, unverified). Crew's own checkpointing and retries run inside one baton leaf. Medium |
| **C. Crew as the orchestrator, baton as skills** | Crew's conductor replaces the home session; baton's skills (installed into `.kiro`, which Crew reads) give its workers the tracker, worktree and PR discipline | baton's home flow (session-start, sweep, cleanup) and fermata lose their role. Largest change to how work is run |

Recommendation: **build A first.** It is the minimum that keeps the current workflow working when
Claude Code goes away, and B and C both need A's kiro install anyway. B and C are mutually
exclusive in practice. Add a Crew spike to Phase 0: install it through `kiro-cli crew`, confirm it
sees a kiro-installed baton's skills, and read the Gateway API. Choose between A, B and C on that
evidence, and on how the employer expects Crew to be used.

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

**Phase 4: the baton state directory, then fermata as a reader of it (§4.1).**
- 4a **The format first:** `references/state.md` (layout, the task, session and event schemas,
  versioning, atomic writes, removal) and `scripts/state.sh write` with tests. No writer or reader
  yet: the interface lands on its own, per *interface first*.
- 4b Writers: `hooks/state-event.sh` and the claude-code `normalise` (fermata's `hook.rs`
  handlers moved here), registered in baton's `hooks.json`; lifecycle writes from `start`,
  `resume`, `pr`, `finish` and `cleanup-worktrees`. `agent.sh sessions` and the sweep read the
  directory.
- 4c fermata as a reader: watch the directory; retire `fermata/hooks`, its session records, the
  subagent scan and every `~/.claude` path except the optional transcript pointer; relaunch
  through `resume-argv`. `DESIGN.md` first, per fermata's rule.
- 4d kiro `normalise` from the Phase 0 findings, registered in `~/.kiro/hooks`.
- 4e fermata typing into panes: per-agent delivery rules (queueing, line clearing, dialogs,
  process match) established for kiro by experiment.

4a–4c are worth doing on Claude Code alone. 4a can start right away, since it needs nothing from
Phase 1, and 4b–4c can run in parallel with Phase 2.

**Not planned:** kiro cloud sessions or the relay; Crew shapes B and C until Phase 0 chooses one;
and porting the user's global `~/.claude` setup (personal skills, memory,
settings) to `~/.kiro`. That last one belongs to the user's own config repo, not maestro, but the
work machine will need it.

---

## 8. Open decisions for the maintainer

Answered 2026-12-02: **why kiro.** The employer is moving off Claude Code to Kiro and provides
both kiro-cli and Crew. That makes Phases 0–2 needed work for the work context, not optionality.

1. **Phase 0 spike: which account and machine?** kiro-cli is installed here (the Homebrew cask),
   but the spike needs `kiro-cli login`. The employer's account (IAM Identity Center or an
   external IdP) is closest to real use, but may not be allowed on a personal machine. A personal
   Free account covers 50 credits, which is enough for a spike, but it is limited to open-weight
   models and Sonnet 4.5.
2. **Crew shape (§5).** Recommended: A now; choose between B and C after the Phase 0 Crew spike,
   informed by how the employer expects Crew to be used.
Answered 2026-12-02: **a well-defined workflow state set**, taking tracker and pull/merge request
status into account, with PRs optional. That is designed in
[`workflow-state-model.md`](./workflow-state-model.md), which defines the `workflow` field of
`tasks/<leaf>.json`.

Answered 2026-12-02: **fermata reads only baton.** baton hooks write the state of active tasks
into a baton data directory in a baton-defined format (the seam), and tools like fermata watch it
(§4.1).

3. **Transcripts (§4.1).** Recommended: keep full transcripts out of the interface. The event log
   carries each turn's prompt and final message, and a session may carry an opaque
   `transcript: {format, path}` pointer that a reader may follow. The alternative is to have
   writers copy whole turns into the directory, which duplicates the agent's store and grows
   without bound.
4. **Tracker facts in the directory?** Superseded by the workflow state model: the facts the
   phase is derived from (tracker status, declared state, PR state) are stored as dated inputs
   beside it, plus the title for display. Descriptions, notes and decisions stay in the tracker.
5. **Home and worker on different agents?** Recommended: design for it in Phase 1 (`launch-argv
   --role`), but build Phase 3 only if asked, since the work context is all kiro.
6. **Timing.** Is there a date by which Claude Code goes away at work? It decides whether
   Phase 2 can wait for Phase 1, or the kiro launch path needs a stopgap (a `handoff.launcher`
   that runs `kiro-cli chat --v3 --trust-workspace …` works today, without the seam).
