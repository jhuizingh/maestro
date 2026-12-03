//! Running git and baton's own scripts. Every failure reads as "no answer".

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Run `prog` with `args` in `cwd`, feeding `stdin`; its stdout if it exits 0.
pub fn run(prog: &Path, args: &[&str], cwd: Option<&Path>, stdin: Option<&str>) -> Option<String> {
    let mut cmd = Command::new(prog);
    cmd.args(args).stderr(Stdio::null()).stdout(Stdio::piped());
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    let mut child = cmd.spawn().ok()?;
    if let Some(input) = stdin {
        // A child that exits without reading would make this fail; its exit status decides.
        let _ = child.stdin.take()?.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `git -C <dir> <args>`, trimmed; `None` when git fails or prints nothing.
pub fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let mut full = vec!["-C", dir.to_str()?];
    full.extend_from_slice(args);
    let out = run(Path::new("git"), &full, None, None)?;
    let out = out.trim_end_matches('\n').to_string();
    (!out.is_empty()).then_some(out)
}

/// A baton script, when it exists.
pub fn script(baton: &Path, name: &str) -> Option<std::path::PathBuf> {
    let p = baton.join("scripts").join(name);
    p.is_file().then_some(p)
}

/// `~` and `~/…` against `$HOME`, as the shell hooks expanded config paths.
pub fn expand_tilde(p: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    if p == "~" {
        home
    } else if let Some(rest) = p.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        p.to_string()
    }
}
