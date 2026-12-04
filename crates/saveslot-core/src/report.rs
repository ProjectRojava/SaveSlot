//! The "Report a bug" link: opens the issue form with the version and platform filled in. Nothing
//! else is attached: no logs, no connection details; the reporter adds those by hand.

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

pub const ISSUES_URL: &str = "https://github.com/ProjectRojava/SaveSlot/issues";

/// `version` e.g. `0.1.0-beta.1 (abc1234, 2026-12-04)`; `platform` e.g. `linux x86_64`.
pub fn bug_report_url(version: &str, platform: &str) -> String {
    let enc = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    format!(
        "{ISSUES_URL}/new?template=bug_report.yml&version={}&os={}",
        enc(version),
        enc(platform)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_carries_only_version_and_platform() {
        let u = bug_report_url("0.1.0-beta.1 (abc, 2026-12-04)", "linux x86_64");
        assert_eq!(
            u,
            "https://github.com/ProjectRojava/SaveSlot/issues/new?template=bug_report.yml&version=0%2E1%2E0%2Dbeta%2E1%20%28abc%2C%202026%2D12%2D04%29&os=linux%20x86%5F64"
        );
        assert_eq!(
            u.matches('&').count(),
            2,
            "exactly the template, version and os parameters"
        );
    }
}
