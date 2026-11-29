//! Stamp the binary with the git commit it was built from and the build time (see DESIGN.md,
//! "Build identity").
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The `version` field of a JSON file, found by `pick`; `None` when the file is absent.
fn json_version(
    path: &Path,
    pick: impl Fn(&serde_json::Value) -> Option<&serde_json::Value>,
) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("{}: not valid JSON: {e}", path.display()));
    let ver = pick(&v)
        .and_then(|v| v.get("version"))
        .and_then(|v| v.as_str());
    Some(
        ver.unwrap_or_else(|| panic!("{}: no fermata version field", path.display()))
            .to_string(),
    )
}

/// Refuse to build when the crate version and the plugin version disagree (see DESIGN.md,
/// "Build identity"): `--version` prints the crate's, users read the plugin's.
fn check_version(dir: &Path) {
    let crate_ver = std::env::var("CARGO_PKG_VERSION").unwrap();
    let plugin = dir.join(".claude-plugin/plugin.json");
    let market = dir.join("../.claude-plugin/marketplace.json");
    println!("cargo:rerun-if-changed={}", plugin.display());
    println!("cargo:rerun-if-changed={}", market.display());
    let found = [
        (plugin.clone(), json_version(&plugin, |v| Some(v))),
        (
            market.clone(),
            json_version(&market, |m| {
                m.get("plugins")?
                    .as_array()?
                    .iter()
                    .find(|p| p.get("name").and_then(|n| n.as_str()) == Some("fermata"))
            }),
        ),
    ];
    for (path, ver) in found {
        if let Some(ver) = ver
            && ver != crate_ver
        {
            panic!(
                "fermata version mismatch: Cargo.toml says {crate_ver}, {} says {ver}. \
                 Bump Cargo.toml, Cargo.lock, plugin.json and the marketplace entry together.",
                path.display()
            );
        }
    }
}

fn main() {
    let dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
    check_version(&dir);
    println!("cargo:rerun-if-env-changed=FERMATA_BUILD_COMMIT");
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    // HEAD moves on checkout; the branch ref (or packed-refs) moves on commit.
    for p in ["HEAD", "packed-refs"] {
        if let Some(f) = git(
            &dir,
            &["rev-parse", "--path-format=absolute", "--git-path", p],
        ) {
            println!("cargo:rerun-if-changed={f}");
        }
    }
    if let Some(r) = git(&dir, &["symbolic-ref", "-q", "HEAD"])
        && let Some(f) = git(
            &dir,
            &["rev-parse", "--path-format=absolute", "--git-path", &r],
        )
    {
        println!("cargo:rerun-if-changed={f}");
    }

    let commit = std::env::var("FERMATA_BUILD_COMMIT")
        .ok()
        .filter(|c| !c.is_empty())
        .or_else(|| {
            let sha = git(&dir, &["rev-parse", "--short=12", "HEAD"])?;
            let dirty =
                git(&dir, &["status", "--porcelain", "--", "."]).is_some_and(|s| !s.is_empty());
            Some(if dirty { format!("{sha}-dirty") } else { sha })
        })
        .unwrap_or_else(|| "unknown".into());
    let when = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
        .unwrap_or_else(chrono::Utc::now);
    println!("cargo:rustc-env=FERMATA_COMMIT={commit}");
    println!(
        "cargo:rustc-env=FERMATA_BUILT={}",
        when.format("%Y-%m-%d %H:%M UTC")
    );
}
