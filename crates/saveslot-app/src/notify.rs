//! Thin notification helper over `window.push_notification`.
//! Info/success auto-dismiss; warnings and errors stay until dismissed.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::{App, Window};

#[allow(dead_code)] // Success/Error are used by Phase 1+ call sites
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Info,
    Success,
    Warning,
    Error,
}

impl Severity {
    pub fn sticky(self) -> bool {
        matches!(self, Severity::Warning | Severity::Error)
    }
}

pub struct Notice {
    pub severity: Severity,
    pub title: String,
    pub body: String,
    /// Extra diagnostic text (SQLSTATE, hint, ...), appended below the body.
    pub details: Option<String>,
}

impl Notice {
    pub fn new(severity: Severity, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            severity,
            title: title.into(),
            body: body.into(),
            details: None,
        }
    }

    #[allow(dead_code)]
    pub fn with_details(mut self, details: impl Into<String>) -> Self {
        self.details = Some(details.into());
        self
    }
}

pub fn notify(window: &mut Window, cx: &mut App, notice: Notice) {
    let message = match &notice.details {
        Some(d) => format!("{}\n{}", notice.body, d),
        None => notice.body.clone(),
    };
    let n = match notice.severity {
        Severity::Info => Notification::info(message),
        Severity::Success => Notification::success(message),
        Severity::Warning => Notification::warning(message),
        Severity::Error => Notification::error(message),
    }
    .title(notice.title)
    .autohide(!notice.severity.sticky());
    window.push_notification(n, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_and_warnings_are_sticky() {
        assert!(Severity::Error.sticky());
        assert!(Severity::Warning.sticky());
        assert!(!Severity::Info.sticky());
        assert!(!Severity::Success.sticky());
    }
}
