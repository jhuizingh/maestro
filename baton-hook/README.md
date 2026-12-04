# baton-hook

baton's agent hooks as one binary: `baton-hook <agent> session-start | pre-tool`, with the hook
payload on stdin. `<agent>` is `claude-code` or `kiro` and picks the payload decoder
(`src/agent.rs`); everything after decoding is shared. See [The hook binary](../baton/README.md#the-hook-binary)
and `docs/kiro-agent-plan.md` §4.2.

| Subcommand | Does | Registered on |
|---|---|---|
| `session-start` | orients a session opening in a context's home or a task's worktree | Claude `SessionStart`; kiro `SessionStart` and `UserPromptSubmit` (once per session) |
| `pre-tool` | the primary-clone guard and the foreign-worktree guard | Claude `PreToolUse` on `Bash`; kiro `PreToolUse` on `execute_bash` |

Until baton 0.37.0 these were three shell hooks (`session-start-detect.sh`, `guard-primary-clone.sh`,
`guard-foreign-worktree.sh`); the binary was held to byte-for-byte parity with them before they were
deleted.

Agents call it through baton's `hooks/run` shim, which passes `--baton-root` and fails open when the
binary is missing. Exit 0 allows (stdout, if any, goes to the agent), exit 2 blocks (stderr goes to
the model), exit 1 is a usage error. Anything unexpected allows.

```bash
cargo install --locked --git https://github.com/<you>/maestro baton-hook   # or --path baton-hook
cargo test -p baton-hook                       # unit tests
bash baton/scripts/test-baton-hook.sh           # every hook test, as Claude Code and as kiro
```

The crate version is baton's plugin version; `build.rs` refuses to build when they differ.
