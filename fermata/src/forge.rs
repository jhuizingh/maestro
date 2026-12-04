//! baton's forge seam (`scripts/forge.sh`, baton's references/forge.md): the one way fermata
//! reads PRs. fermata never runs the forge's own tool (`gh`); the context's `integration.forge`
//! picks the backend.
use crate::util::run_cmd;
use std::path::{Path, PathBuf};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct Forge {
    pub script: PathBuf,
    /// Extra environment for every call: tests put a stub tool first on `PATH`.
    pub env: Vec<(String, String)>,
}

impl Forge {
    pub fn new(baton: &Path) -> Self {
        Self {
            script: baton.join("scripts/forge.sh"),
            env: vec![],
        }
    }

    /// `forge.sh --context - <args>`, the context JSON on stdin (`{}` when there is none, which
    /// selects the default backend). Exit 3, "no such change", comes back as `no_such`; any
    /// other failure as the forge's reason, the last line it wrote to stderr.
    pub fn call(&self, ctx_json: &str, args: &[String], no_such: &str) -> Result<String, String> {
        let mut argv = vec![
            self.script.to_string_lossy().into_owned(),
            "--context".into(),
            "-".into(),
        ];
        argv.extend(args.iter().cloned());
        let ctx = if ctx_json.trim().is_empty() {
            "{}"
        } else {
            ctx_json
        };
        let env: Vec<(&str, &str)> = self
            .env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let verb = args.first().map(String::as_str).unwrap_or("");
        let out = run_cmd(
            "bash",
            &argv,
            Some(&std::env::temp_dir()),
            &env,
            Some(ctx.as_bytes()),
            TIMEOUT,
        )
        .map_err(|e| format!("forge {verb}: {e}"))?;
        match out.status {
            Some(0) => Ok(out.stdout),
            Some(3) => Err(no_such.to_string()),
            s => Err(out
                .stderr
                .lines()
                .rev()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("forge {verb} exited {s:?}"))),
        }
    }

    /// Who the forge's tool is logged in as (`whoami`).
    pub fn whoami(&self, ctx_json: &str) -> Result<String, String> {
        let out = self.call(ctx_json, &["whoami".into()], "whoami: no answer")?;
        serde_json::from_str::<serde_json::Value>(&out)
            .ok()
            .and_then(|v| v.get("login")?.as_str().map(str::to_string))
            .filter(|l| !l.is_empty())
            .ok_or_else(|| "forge whoami: no login".to_string())
    }
}

/// A `gh` stub first on `PATH`, for tests that run the real forge.sh: `body` is the script's
/// body after `#!/bin/sh`, and every call is logged to `<dir>/bin/gh.log`.
#[cfg(test)]
pub fn stub_gh(dir: &Path, body: &str) -> Forge {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let gh = bin.join("gh");
    std::fs::write(
        &gh,
        format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >>\"$0.log\"\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap_or_default();
    let baton = Path::new(env!("CARGO_MANIFEST_DIR")).join("../baton");
    Forge {
        env: vec![("PATH".into(), format!("{}:{path}", bin.display()))],
        ..Forge::new(&baton)
    }
}
