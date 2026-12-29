//! Thin notification helper over `window.push_notification`.
//! Info/success auto-dismiss; warnings and errors stay until dismissed.

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::notification::Notification;
use gpui_kit::{Anchor, App, InteractiveElement as _, SharedString, Window};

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
    action: Option<(String, Action)>,
}

type Action = Rc<dyn Fn(&mut Window, &mut App)>;

impl Notice {
    pub fn new(severity: Severity, title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            severity,
            title: title.into(),
            body: body.into(),
            action: None,
        }
    }

    /// With one button, which closes the notice too.
    pub fn with_action(
        mut self,
        label: String,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some((label, Rc::new(run)));
        self
    }
}

/// Marker type that namespaces notification ids.
struct NoticeKey;

/// Title and text of every notice so far, which a notification does not give back.
#[cfg(test)]
#[derive(Default)]
struct Said(Vec<(String, String)>);

#[cfg(test)]
impl gpui_kit::Global for Said {}

/// The texts of the notices shown so far.
#[cfg(test)]
pub fn said_for_test(cx: &mut App) -> Vec<String> {
    let said = cx.default_global::<Said>().0.iter();
    said.map(|(_, body)| body.clone()).collect()
}

#[cfg(test)]
pub fn titles_for_test(cx: &mut App) -> Vec<String> {
    let said = cx.default_global::<Said>().0.iter();
    said.map(|(title, _)| title.clone()).collect()
}

pub fn notify(window: &mut Window, cx: &mut App, notice: Notice) {
    #[cfg(test)]
    cx.default_global::<Said>()
        .0
        .push((notice.title.clone(), notice.body.clone()));
    let message = notice.body.clone();
    let n = match notice.severity {
        Severity::Info => Notification::info(message),
        Severity::Success => Notification::success(message),
        Severity::Warning => Notification::warning(message),
        Severity::Error => Notification::error(message),
    }
    // The id is the text itself: the same notice shown twice is one notification, not a stack.
    .id1::<NoticeKey>(id(&notice.title, &notice.body))
    .title(notice.title)
    // Below, so that a notice that stays does not cover the tabs and toolbar buttons.
    .placement(Anchor::BottomRight)
    .autohide(!notice.severity.sticky());
    let n = match notice.action {
        None => n,
        Some((label, run)) => n.action(move |_, _, cx| {
            let run = run.clone();
            Button::new("notice-action")
                .debug_selector(|| "notice-action".into())
                .label(label.clone())
                .on_click(cx.listener(move |n, _, window, cx| {
                    n.dismiss(window, cx);
                    let run = run.clone();
                    window.defer(cx, move |window, cx| run(window, cx));
                }))
        }),
    };
    window.push_notification(n, cx);
}

fn id(title: &str, body: &str) -> SharedString {
    format!("{title}\n{body}").into()
}

/// Take a notice away whose reason is gone. Nothing happens if the user has closed it.
pub fn dismiss(window: &mut Window, cx: &mut App, title: &str, body: &str) {
    window.remove_notification1::<NoticeKey>(id(title, body), cx);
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
