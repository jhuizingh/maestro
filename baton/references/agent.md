# The agent provider interface

baton drives a coding agent: it opens sessions in it, installs itself into it, and asks what it
can do. It does all of that through **one seam**, `scripts/agent.sh`. `agent.type` in a context's
`context.yaml` selects the backend that answers, and that selection is the only place in baton
that knows which agent it is.

This file is the contract: the verb set, the shapes that cross the seam, and what a new backend
has to implement. Read it before adding a verb, a backend, or a caller. It is the same shape as
the tracker seam ([tracker.md](./tracker.md)), on purpose.

```
  skills, scripts, hooks, shell/baton.zsh, frontend.sh (for fermata)
          │
          │  agent.sh <verb> …                  ← the only thing callers may use
          ▼
  scripts/agent.sh                             ← dispatch: reads agent.type (default claude-code)
          │
          ├─ scripts/agent/claude-code.sh       ← implemented
          └─ scripts/agent/kiro.sh              ← implemented (docs/kiro-agent-plan.md, phase 2)
```

## Why a seam at all

baton was written for Claude Code, and the assumption is spread across launch commands, the plugin
update in `align`, hook payloads and skill text (`docs/kiro-agent-plan.md` §2 counts it). A second
agent added by editing each of those sites would leave the seam shaped like the second agent
too. So the seam lands first, with only today's behaviour behind it: **with `agent.type:
claude-code` (or no `agent` block at all) nothing a user sees changes.**

## Calling it

```bash
# Locate baton: harness env → locate pointer → install record → newest cached, then the dev clone unless older (references/locating-baton.md)
BATON="${CLAUDE_PLUGIN_ROOT:-}"; _DEV=; [ -n "$BATON" ] && [ -d "$BATON/scripts" ] || { _DEV="$HOME/code/maestro/baton"; BATON="$(cat "${XDG_CONFIG_HOME:-$HOME/.config}/baton/root" 2>/dev/null)"; }
_BP="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/plugins"
[ -d "$BATON/scripts" ] || BATON="$(jq -r '.plugins["baton@maestro"] // [] | ((.[] | select(.scope=="user")) // .[0]) | .installPath // empty' "$_BP/installed_plugins.json" 2>/dev/null)"
[ -d "$BATON/scripts" ] || BATON="$(ls -d "$_BP"/cache/maestro/baton/* 2>/dev/null | sort -V | tail -1)"
[ -d "$_DEV/scripts" ] && { _IV="$(jq -r '.version // empty' "$BATON/.claude-plugin/plugin.json" 2>/dev/null)"; [ "$(printf '%s\n' "$_IV" "$(jq -r '.version // empty' "$_DEV/.claude-plugin/plugin.json" 2>/dev/null)" | sort -V | head -1)" = "$_IV" ]; } && BATON="$_DEV"
[ -d "$BATON/scripts" ] || { echo "baton: cannot locate plugin scripts (set CLAUDE_PLUGIN_ROOT or install the plugin)" >&2; exit 1; }
AGENT="$BATON/scripts/agent.sh"
"$AGENT" --context - launch-argv --role worker --dir "$WT" <<<"$CTX"
```

Options accepted before the verb:

| option | meaning |
|---|---|
| `--context <file\|->` | pre-resolved context JSON (`-` reads stdin). Default: run `resolve-context.sh`. An explicit context that is unreadable or not JSON is a usage error. |
| `--type <name>` | override the backend. For callers with no context yet (`baton:configure`) and for tests. |

Backend selection, in order: `--type`, then `.agent.type` from the context, then **`claude-code`**,
so a context with no `agent` block keeps working unchanged. A context that fails to resolve also
gets `claude-code`: nothing an agent verb does can write to the wrong place, so there is no
misdirection to guard against.

`agent.sh` exports into the backend:

| variable | value |
|---|---|
| `BATON_AGENT_TYPE` | the selected backend |
| `BATON_AGENT_CONFIG` | the context's whole `agent` block as JSON (`{}` with none). A backend reads **its own** keys from it (`agent.kiro.agent`, say), so the dispatcher never learns them. |
| `BATON_ROOT` | the baton directory `agent.sh` itself runs from, for an installer that needs its own source |

### Exit status

| code | meaning |
|---|---|
| 0 | the verb succeeded |
| 1 | usage error, unknown verb, unreadable context, missing backend, or a backend that broke the output contract |
| 4 | **unsupported**: this backend does not implement this verb |

A caller may continue past a 4 (and should, for anything optional); a 1 is a bug to report.

## The verb set

JSON on stdout unless noted.

### Launching sessions

| verb | returns |
|---|---|
| `launch-argv --role home\|worker [--dir <path>] [--prompt <text>] [--unattended] [--format json\|sh]` | a **launch object** (below) for a new session of the given role |
| `resume-argv <session-id> [--dir <path>] [--format json\|sh]` | a launch object that reopens an existing session |

`--role` picks the default first prompt, which belongs to the backend because it names a skill:
`claude-code` sends `run baton:session-start` to a home session and **nothing** to a worker, which
is oriented by the SessionStart hook instead. `kiro` sends `run baton-session-start` and `run
baton-resume`: its SessionStart hook orients a worker too, and the prompt is the backup for a
machine whose hooks file or hook binary is missing. `--prompt` replaces the role's default.

`--unattended` means "run without permission prompts". It is what `handoff.dangerous: true` and
`baton-start --dangerous` ask for, and each backend maps it onto its own flag (`claude-code`:
`--dangerously-skip-permissions`; `kiro`: `--trust-all-tools`, which kiro confirms on every launch
until `chat.disableTrustAllConfirmation` is set; `health` checks it).

`--dir` is the directory the session is launched in. When it is given, `agent.sh` puts two things
at the front of `argv`, returns them as `prefix` too, and adds `record`:

1. **baton's launch step**, `<baton>/hooks/run launch --agent <type> --dir <dir> --`. It runs in
   the pane, as the pane's own process: it writes the provisional session record
   ([state.md](./state.md), "launches/") with its pid and `$TMUX_PANE`, then `exec`s the rest, so
   the agent keeps that pid. It fails open: with no `baton-hook` binary, an old one, or any error,
   the agent still starts and only the record is missing.
2. `env BATON_SESSION_DIR=<dir>`, so the variable is set in that one process and nowhere else.
   See [`BATON_SESSION_DIR`](#baton_session_dir) for why it is scoped that way rather than
   exported.

The backend never sees `--dir`. Every path baton opens a session by goes through here
(`baton:start`'s plain-tmux hand-off, the home command in `shell/baton.zsh`, and a frontend's
`frontend.sh resume-argv`), so every one of them writes the record. A `handoff.launcher` that runs
the agent itself gets the prefix as `{agent_prefix}` / `AGENT_PREFIX` and should put it in front
of its command.

`record` is the launch step on its own, `<baton>/hooks/run launch --agent <type> --dir <dir>
--record-only`: the same record with no seat, and no command. `baton:start` runs it just before
its launcher or plain tmux, so a worker shows as starting even when its launcher leaves out
`{agent_prefix}`; when the launch step runs too, the two writes are one record
([state.md](./state.md), "launches/"). It always exits 0.

`--format sh` prints `argv` as one shell command line instead of JSON, quoting only the words that
need it. Use it where a string is the only thing a consumer takes: `tmux new-session`'s command
and `tmux send-keys`. Never build that string yourself: one quoting rule, here, is the point.

#### Launch object

```json
{
  "argv": ["/b/hooks/run", "launch", "--agent", "claude-code", "--dir", "/w/jbh-1-x", "--",
           "env", "BATON_SESSION_DIR=/w/jbh-1-x", "claude", "--dangerously-skip-permissions"],
  "args": ["--dangerously-skip-permissions"],
  "prefix": ["/b/hooks/run", "launch", "--agent", "claude-code", "--dir", "/w/jbh-1-x", "--",
             "env", "BATON_SESSION_DIR=/w/jbh-1-x"],
  "record": ["/b/hooks/run", "launch", "--agent", "claude-code", "--dir", "/w/jbh-1-x",
             "--record-only"]
}
```

| field | meaning |
|---|---|
| `argv` | the full command: the prefix when `--dir` was given, the agent's program, its flags, then the first prompt if there is one. Run it as-is, never re-split. |
| `prefix` | the words `argv` starts with before the agent's program: the launch step and the `env` prefix, empty without `--dir`. A `handoff.launcher` gets it shell-quoted as `{agent_prefix}` / `AGENT_PREFIX`. |
| `record` | only with `--dir`: the command that writes the launch record with no seat and runs nothing. Run it as-is before handing off to a launcher. |
| `args` | the agent's **flags** only: no program (nor a subcommand such as kiro's `chat`), no prompt, no `env` prefix. This is what a `handoff.launcher` receives as `{agent_args}` / `AGENT_ARGS` (and `{claude_args}` / `CLAUDE_ARGS`), space-joined. A launcher that runs the agent itself adds the program and any prompt of its own. |

`agent.sh` checks the backend's output (`argv` a non-empty array of strings, `args` an array of
strings) and exits 1 if it is anything else, so a broken backend cannot hand a caller a command to
run.

**`args` must not contain whitespace inside one flag.** `AGENT_ARGS` is space-joined and launchers
split it on whitespace; the tmuxinator launcher in the jbh context looks for the exact token
`--dangerously-skip-permissions`. That is also why the prompt is not in `args`: it has spaces.

### Installing

| verb | does |
|---|---|
| `install` | installs baton into the agent. Prints what it did, as text. Idempotent. |
| `update` | refreshes an existing install to the latest published baton. Prints what changed, as text. |

`claude-code`: `install` adds the `maestro` marketplace if it is missing and installs
`baton@maestro`; `update` is `claude plugins marketplace update maestro` followed by
`claude plugins update baton@maestro`. `baton:session-start`'s `align` step runs `update`.

`kiro`: there is no marketplace, so baton installs from a **git clone of maestro**, run as
`<clone>/baton/scripts/agent.sh --type kiro install`. The clone must be a primary clone, not a
linked worktree (cleanup deletes those) and not a Claude plugin cache. `install` writes three
things, all rebuilt from the clone each time:

- a power named `baton`, installed with `kiro-cli powers install`. It holds every skill as
  `baton-<x>` (kiro has no `plugin:skill` namespace, and a skill's `name` must equal its folder),
  with each `baton:<skill>` in the text rewritten to `baton-<skill>`, plus `references/` and
  `README.md` so the skills' relative links resolve;
- `~/.kiro/hooks/baton.json`, since a power cannot carry hooks: SessionStart and UserPromptSubmit
  run `hooks/run kiro session-start` (a resumed session fires only the second), PreToolUse on
  `execute_bash` runs `hooks/run kiro pre-tool`, and UserPromptSubmit, SessionStart, PreToolUse,
  Stop and SessionEnd run `hooks/run kiro event`, which writes the session to the state directory
  (`state.md`). These need the `baton-hook` binary;
- the locate pointer, naming the clone's `baton/`.

`update` runs `git pull --ff-only` in the clone when it is on its default branch with no local
changes (and says why not otherwise), then `install`. A running kiro session reads a skill from
disk each time it is invoked, so the new skills apply at once.

**The locate pointer.** An installer whose agent leaves no install record that the locate cascade
can read **must** write the pointer file `${XDG_CONFIG_HOME:-$HOME/.config}/baton/root`, holding the
absolute path of the installed baton directory (the one with `scripts/` in it) and nothing else.
That is how a skill running under that agent finds baton's scripts
([locating-baton.md](./locating-baton.md)). `claude-code` does **not** write it: Claude Code's own
install record already answers, and a pointer written by `install` would go stale the first time
someone ran `claude plugins update` by hand, then outrank the record that is right.

### Describing the agent

| verb | returns |
|---|---|
| `capabilities` | a **capabilities object** (below) |
| `skill-ref <name>` | plain text: how to name baton skill `<name>` to this agent (`claude-code`: `baton:<name>`; `kiro`: `baton-<name>`) |
| `health` | `{checks: [{name, status, detail, fix?}]}`, the shape of `tracker.sh health`: `status` is `ok`, `warn`, `fail` or `skip`, and `fix` is a command that repairs it. `baton:doctor` prints them. |
| `sessions` | the live sessions on this machine, the normalised `{id,name,cwd,status,waiting_for,leaf,context}` array of `scripts/sessions.sh` (`references/sweep.md`) |

`health` for `claude-code` checks that `claude` is installed, and warns (fix: `claude plugins uninstall fermata@maestro`) while the retired fermata plugin is still installed or enabled; that check is absent once it is gone. For `kiro`: `kiro-cli` installed and
signed in, the power at this baton's version, the hooks file running this baton's `hooks/run`, the
locate pointer naming this baton, and `chat.disableTrustAllConfirmation` set (a warning: only
unattended launches need it, and accepting it is the user's call).

`sessions` is how callers list sessions (the sweep does); `scripts/sessions.sh` is the backend
layer underneath, not something to call. `$BATON_SESSIONS_TYPE`, when set, overrides which
`scripts/sessions/<type>.sh` answers, whatever the agent: a deprecated override kept for tests.

`sessions` reads baton's state directory for every agent (`scripts/sessions/state.sh`, through
`hooks/run state sessions`), so no agent's own files or CLI are asked. kiro's hooks write that
directory too; for a session they missed (started before the install), `kiro` also lists the live
leases it doesn't know from kiro's own lease files: a
session is live while the process its lease names is running, and its status is `unknown`, because
kiro's own `status` field reads `idle` while a session is busy.

Each session names the task it works on, `leaf` and `context`: the session file's own, else the
task record in the state directory whose `worktree` holds the session's cwd (`hooks/run state
read`). That is how a kiro lease is placed on its task, with no identity carrier read.

#### Capabilities object

```json
{
  "background_agents": true,
  "scheduler": true,
  "hook_context_format": "json",
  "shell_tool_names": ["Bash"],
  "modal_ask_tools": ["AskUserQuestion"],
  "transcripts": "claude-code-jsonl"
}
```

| field | meaning |
|---|---|
| `background_agents` | the agent can run a subagent in the background and notify the session when it finishes. False means skills take their `--inline` path. |
| `scheduler` | the agent can schedule a recurring prompt inside a session (the `sweep` startup task's recurring half). |
| `hook_context_format` | how a SessionStart hook adds context: `json` (`hookSpecificOutput.additionalContext`) or `stdout` (plain text). `baton-hook <agent> session-start` answers in this agent's format. |
| `shell_tool_names` | the tool names a PreToolUse hook sees for shell commands. |
| `modal_ask_tools` | modal ask-the-user tools that baton's plain-text question convention bans by name. |
| `transcripts` | the transcript format a reader would find, or `null`. Informational: transcripts are outside baton's interface. |

`kiro` answers `background_agents: false`, `scheduler: false`, `hook_context_format: "stdout"`,
`shell_tool_names: ["execute_bash"]`, no modal ask tools, and `transcripts: "kiro-jsonl"`.

A backend may add fields; a caller treats a missing field as false or empty.

### Freshness

| verb | returns |
|---|---|
| `freshness [--no-fetch] [--running <version\|root>] [--format json\|env]` | a **freshness object** (below): is the baton this agent runs the latest published one? |

It **reports**; it never decides whether to update. `align` runs `update` unconditionally and then
asks `freshness` what happened, so `update-available` after an update means the update did not
take. `--no-fetch` skips refreshing the release channel, for a caller that just did.

`--running` names the copy being run, as a version or a plugin root. The default is the backend
script's own location, which is the copy a skill's shell located, usually the installed one, so
a caller that knows where its skill text came from passes that (`scripts/running-check.sh` does).
A backend whose sessions always run the installed copy accepts it and ignores it.

`--format env` prints `export K='V'` lines for `eval`, rendered by `agent.sh` (one quoting rule):
`RUNNING_VERSION`, `INSTALLED_VERSION`, `LATEST_VERSION`, `PLUGIN_STATE`, `PLUGIN_ACTION`,
`PLUGIN_COMMAND`, `RUNNING_DRIFT` and `PLUGIN_WARNINGS` (newline-joined). `agent.sh` checks the object's shape and
exits 1 on a malformed one.

#### Freshness object

```json
{"running": "0.34.0", "installed": "0.35.0", "latest": "0.35.0",
 "state": "restart-needed", "action": "restart", "command": "", "running_drift": "behind",
 "warnings": []}
```

| field | meaning |
|---|---|
| `running` | the version whose skills this session runs; `""` when unknown (a working clone, say) |
| `installed` | the version the agent has installed; `""` when not installed |
| `latest` | the version the release channel advertises; `""` when it could not be read |
| `state` | one finding, worst first: `update-available`, `restart-needed`, `not-installed`, `unknown`, `current`. **Never `current` when `latest` is unknown.** |
| `action` | `update`, `restart`, `install`, `investigate` or `none` |
| `command` | the shell command for `action`, `""` for `none`, `restart` and `investigate` |
| `running_drift` | `running` against `installed` alone, whatever `state` says: `none`, `behind` (an update landed after the session started), `ahead` (the install record is older than the running copy) or `unknown` |
| `warnings` | strings, each meant to be shown, independent of `state` |

`state` reports the worst finding only, so `update-available` hides a restart that is also needed.
`running_drift` answers that question alone. `scripts/running-check.sh` uses it for the warning
that `baton:start` and `baton:resume` print before they write a worktree's identity carrier.

**That warning never asks for confirmation (jbh-oyt).** A stale running copy is worth saying, but
not worth stopping for:
- The damage is recoverable. A carrier an old baton failed to write is backfilled by the next
  `baton:resume`, which runs in a fresh session on the installed version. That is how the case
  that prompted this healed on its own.
- The fix costs more than the risk. A restart loses the session's context, and only the user can
  weigh that.
- A confirm would stall the unattended paths, such as home-session dispatch and `autonomous-safe`
  work.
- The check can be wrong in the cautious direction. An install record that is itself stale shows
  as `ahead`.

The skills repeat the line word for word and carry on.
A backend may add fields. `claude-code` is `scripts/freshness/claude-code.sh` (its header says
where each value may and may not be read from, and why); `latest` comes from the marketplace
clone's origin default-branch ref, and it adds the `*_source` and `marketplace_*` fields. `kiro`
reports `running` equal to `installed`, since a kiro session reads each skill from the installed
power when it is invoked, so it is never `restart-needed`. Its `installed` is the power's version
and its `latest` the maestro clone's origin default branch, never the checkout; it warns when the
clone is parked on another branch.

## BATON_SESSION_DIR

The directory a session was launched in, set by every baton launch path through `launch-argv
--dir`. The foreign-worktree guard (`baton-hook pre-tool`) reads the session's own task from that directory's
identity carrier, falling back to `CLAUDE_PROJECT_DIR` when it is unset. That fallback is what keeps
sessions working when baton did not launch them, or when a launcher drops the environment (a
tmuxinator project attached to a running tmux server, for instance).

It is set on the one process, never exported into a shell or a tmux session's environment. An
exported value outlives the session: the next agent started from that shell, or from another pane
in that tmux session, would inherit a directory that is not its own and be guarded as if it were
another task's session.

## Configuration

```yaml
agent:
  type: claude-code      # the backend; an enum in context.schema.json of the backends that exist
  claude-code: {}        # backend-owned settings, passed through as BATON_AGENT_CONFIG
  kiro:
    agent: ""            # kiro-cli chat --agent <name>; empty: kiro's default agent
    model: ""            # kiro-cli chat --model <id>; empty: kiro's default
```

The whole block is optional. `handoff.dangerous` keeps its name and means "launch workers
unattended", mapped per backend.

## Writing a backend

A backend is `scripts/agent/<type>.sh`, run as its own process (never sourced), with
`BATON_AGENT_TYPE`, `BATON_AGENT_CONFIG` and `BATON_ROOT` in its environment. It gets the verb and
its arguments, minus anything `agent.sh` handles itself (`--dir`, `--format`).

1. Implement `launch-argv`, `resume-argv`, `install`, `update`, `freshness`, `capabilities`,
   `skill-ref`, `health` and `sessions` (`sessions` runs `scripts/sessions.sh list`, which reads baton's state
   directory through the `state` backend; add `scripts/sessions/<type>.sh` only to list sessions your
   agent keeps in files of its own, as `kiro` does).
   Exit 4 for any verb you cannot support, never a silent success.
2. For `launch-argv`, print `{"argv": [...], "args": [...]}` with no `env` prefix.
3. If your agent leaves no install record the cascade reads, write the locate pointer in
   `install` and `update`.
4. Add the type to the `agent.type` enum in `context.schema.json`. `test-agent.sh` fails when the
   enum and the backend files disagree.
5. Add its cases to `scripts/test-agent.sh`, with the agent's binary stubbed.
