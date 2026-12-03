//! Refuse to build when the crate version and baton's plugin version disagree: the binary and the
//! plugin are one number (docs/kiro-agent-plan.md §4.2), and `hooks/run` passes the plugin's.
use std::path::Path;

fn version(path: &Path, pick: impl Fn(&serde_json::Value) -> Option<&serde_json::Value>) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let v: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("{}: not valid JSON: {e}", path.display()));
    pick(&v)
        .and_then(|v| v.get("version"))
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| panic!("{}: no baton version field", path.display()))
        .to_string()
}

fn main() {
    let dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let crate_ver = std::env::var("CARGO_PKG_VERSION").unwrap();
    let plugin = dir.join("../baton/.claude-plugin/plugin.json");
    let market = dir.join("../.claude-plugin/marketplace.json");
    println!("cargo:rerun-if-changed={}", plugin.display());
    println!("cargo:rerun-if-changed={}", market.display());
    // `cargo install --git` builds from a checkout that has both files; a packaged crate would not.
    if !plugin.exists() {
        return;
    }
    let found = [
        (&plugin, version(&plugin, |v| Some(v))),
        (
            &market,
            version(&market, |m| {
                m.get("plugins")?
                    .as_array()?
                    .iter()
                    .find(|p| p.get("name").and_then(|n| n.as_str()) == Some("baton"))
            }),
        ),
    ];
    for (path, ver) in found {
        assert!(
            ver == crate_ver,
            "baton-hook version mismatch: Cargo.toml says {crate_ver}, {} says {ver}. \
             Bump baton-hook/Cargo.toml, Cargo.lock, baton's plugin.json and the marketplace entry together.",
            path.display()
        );
    }
}
