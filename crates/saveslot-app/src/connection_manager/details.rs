//! The panel beside the connection list: what the selected connection points at, how it signs in,
//! which server it reached last time and when, and its actions. It only shows the profile; changes
//! go through the form's dialog.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use saveslot_core::{AuthMethod, ConnectionProfile, folders};

use super::{ConnectionManager, engine_icon, env_badge};
use crate::actions::*;
use crate::i18n::t;
use crate::keymap::CTX_CONNECTION_MANAGER;
use crate::state::AppState;
use crate::theme::{env_color, is_dark};
use crate::ui;

/// Width of the details panel.
const PANEL_WIDTH: f32 = 420.;

/// How long ago a connection was last used, in the buckets the list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Age {
    Never,
    JustNow,
    Minutes(u64),
    Hours(u64),
    Days(u64),
}

/// `then` is unix seconds, 0 for never (what `AppState::last_used` returns). A clock that went
/// backwards counts as just now.
pub(super) fn age(now: u64, then: u64) -> Age {
    if then == 0 {
        return Age::Never;
    }
    match now.saturating_sub(then) {
        0..60 => Age::JustNow,
        s @ 60..3_600 => Age::Minutes(s / 60),
        s @ 3_600..86_400 => Age::Hours(s / 3_600),
        s => Age::Days(s / 86_400),
    }
}

pub(super) fn age_text(age: Age) -> String {
    match age {
        Age::Never => t!("connections-never-connected"),
        Age::JustNow => t!("connections-just-now"),
        Age::Minutes(n) => t!("connections-minutes-ago", n = n),
        Age::Hours(n) => t!("connections-hours-ago", n = n),
        Age::Days(n) => t!("connections-days-ago", n = n),
    }
}

pub(super) fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// One fact about the profile: a small label above its value. `wide` facts take a whole row.
struct Field {
    label: SharedString,
    value: SharedString,
    wide: bool,
}

impl Field {
    fn new(label: String, value: impl Into<SharedString>, wide: bool) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            wide,
        }
    }
}

fn fields(p: &ConnectionProfile, last_used: Age) -> Vec<Field> {
    let mut out = Vec::new();
    if let Some(s) = p.sqlite.as_ref().filter(|_| !p.engine.is_networked()) {
        out.push(Field::new(
            t!("connections-field-file"),
            s.path.display().to_string(),
            true,
        ));
    } else {
        let sign_in = match p.auth {
            AuthMethod::Password => format!(
                "{} · {}",
                t!("connections-sign-in-password"),
                p.auth_source.label()
            ),
            AuthMethod::Cert => t!("connections-sign-in-cert"),
            AuthMethod::None => t!("connections-sign-in-none"),
        };
        out.extend([
            Field::new(t!("connections-field-host"), p.host.clone(), true),
            Field::new(t!("connections-field-port"), p.port.to_string(), false),
            Field::new(t!("connections-field-database"), p.database.clone(), false),
            Field::new(t!("connections-field-user"), p.user.clone(), false),
            Field::new(t!("connections-field-sign-in"), sign_in, false),
            Field::new(t!("connections-field-tls"), p.tls.mode.as_str(), false),
            Field::new(t!("connections-field-route"), p.transport.label(), false),
        ]);
    }
    if let Some(f) = &p.folder {
        out.push(Field::new(t!("connections-field-folder"), f.clone(), false));
    }
    out.push(Field::new(
        t!("connections-field-last-connected"),
        age_text(last_used),
        false,
    ));
    out
}

impl ConnectionManager {
    pub(super) fn render_details(
        &self,
        p: &ConnectionProfile,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let dark = is_dark(cx);
        let (muted, border, fg) = (
            cx.theme().muted_foreground,
            cx.theme().border,
            cx.theme().foreground,
        );
        let tile_bg = cx.theme().muted;
        let shown = folders::effective_color(p.color, p.folder.as_deref(), &self.folders);
        let st = cx.global::<AppState>();
        // The profile only knows its driver; a PostgreSQL profile may reach CockroachDB.
        let server: SharedString = st
            .last_server(p.id)
            .map(str::to_owned)
            .unwrap_or_else(|| {
                p.expected_flavor
                    .map_or(p.engine, |f| f.engine())
                    .display_name()
                    .to_owned()
            })
            .into();
        let last_used = age(now_secs(), st.last_used(p.id));
        let connecting = self.connecting.is_some();

        let header = h_flex()
            .gap(ui::space::MD)
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(40.))
                    .rounded(ui::RADIUS)
                    .bg(tile_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(env_color(shown, dark).unwrap_or(muted))
                    .child(Icon::new(engine_icon(p)).size_5()),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(ui::text::LG)
                            .font_semibold()
                            .text_color(fg)
                            .child(p.name.clone()),
                    )
                    .child(
                        h_flex()
                            .gap(ui::space::SM)
                            .child(ui::caption(server, cx))
                            .children(env_badge(shown, dark))
                            .children(
                                p.read_only
                                    .then(|| ui::badge(t!("connections-read-only"), muted)),
                            ),
                    ),
            );

        let actions = h_flex()
            .gap(ui::space::SM)
            .child(
                Button::new("details-connect")
                    .small()
                    .primary()
                    .icon(IconName::Play)
                    .label(t!("connections-connect"))
                    .loading(connecting)
                    .disabled(connecting)
                    .tooltip_with_action(t!("connections-connect-tip"), &Connect, None)
                    .on_click(cx.listener(|this, _, window, cx| this.connect_selected(window, cx))),
            )
            .child(
                Button::new("details-edit")
                    .small()
                    .outline()
                    .icon(IconName::Pencil)
                    .label(t!("connections-edit-button"))
                    .tooltip_with_action(t!("connections-edit-button"), &EditConnection, None)
                    .on_click(cx.listener(|this, _, window, cx| this.edit_selected(window, cx))),
            )
            .child(ui::spacer())
            .child(
                ui::action_button(
                    "details-duplicate",
                    IconName::Copy,
                    t!("connections-duplicate"),
                    &DuplicateConnection,
                )
                .on_click(cx.listener(|this, _, window, cx| this.duplicate_selected(window, cx))),
            )
            .children(p.engine.is_networked().then(|| {
                ui::action_button(
                    "details-copy-string",
                    IconName::Link,
                    t!("connections-copy-string"),
                    &CopyConnectionString,
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.copy_connection_string(window, cx)),
                )
            }))
            .child(
                ui::action_button(
                    "details-delete",
                    IconName::Trash,
                    t!("connections-delete-button"),
                    &DeleteConnection,
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.confirm_delete_selected(window, cx)),
                ),
            );

        let field = |f: Field| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(ui::text::XS)
                        .text_color(muted)
                        .child(f.label),
                )
                .child(
                    // Host names and file paths keep both ends readable.
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .text_size(ui::text::MD)
                        .child(f.value),
                )
        };
        let mut rows = v_flex().gap(ui::space::MD);
        let mut pending: Option<Field> = None;
        for f in fields(p, last_used) {
            if f.wide {
                if let Some(left) = pending.take() {
                    rows = rows.child(
                        h_flex()
                            .gap(ui::space::LG)
                            .child(field(left))
                            .child(div().flex_1()),
                    );
                }
                rows = rows.child(field(f));
            } else if let Some(left) = pending.take() {
                rows = rows.child(
                    h_flex()
                        .gap(ui::space::LG)
                        .child(field(left))
                        .child(field(f)),
                );
            } else {
                pending = Some(f);
            }
        }
        if let Some(left) = pending {
            rows = rows.child(
                h_flex()
                    .gap(ui::space::LG)
                    .child(field(left))
                    .child(div().flex_1()),
            );
        }

        let hint = |label: String, action: &dyn gpui_kit::Action| {
            ui::shortcut_hint_in(label, action, Some(CTX_CONNECTION_MANAGER), window, cx)
        };
        let hints = v_flex()
            .gap(ui::space::XS)
            .child(hint(t!("connections-connect"), &Connect))
            .child(hint(t!("connections-edit-button"), &EditConnection))
            .child(hint(t!("connections-duplicate"), &DuplicateConnection))
            .child(hint(t!("connections-delete-button"), &DeleteConnection))
            .child(hint(t!("connections-next"), &SelectNextConnection));

        v_flex()
            .id("connection-details")
            .flex_shrink_0()
            .w(px(PANEL_WIDTH))
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(border)
            .p(ui::space::XL)
            .gap(ui::space::LG)
            .child(header)
            .child(actions)
            .child(div().h(px(1.)).bg(border))
            .child(rows)
            .child(ui::spacer())
            .child(hints)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Age, age};

    #[test]
    fn ages_fall_into_the_buckets_the_list_shows() {
        let now = 1_000_000;
        assert_eq!(age(now, 0), Age::Never);
        assert_eq!(age(now, now), Age::JustNow);
        assert_eq!(age(now, now + 30), Age::JustNow, "clock went backwards");
        assert_eq!(age(now, now - 59), Age::JustNow);
        assert_eq!(age(now, now - 60), Age::Minutes(1));
        assert_eq!(age(now, now - 3_599), Age::Minutes(59));
        assert_eq!(age(now, now - 3_600), Age::Hours(1));
        assert_eq!(age(now, now - 86_399), Age::Hours(23));
        assert_eq!(age(now, now - 86_400), Age::Days(1));
        assert_eq!(age(now, now - 10 * 86_400), Age::Days(10));
    }
}
