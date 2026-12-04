//! Records the git commit for the About dialog (`unknown` outside a git checkout).

fn main() {
    let hash = std::process::Command::new("git")
        .args(["rev-parse", "--short=10", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=SAVESLOT_GIT_HASH={hash}");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
}
