//! The panel beside the connection list: what the selected connection points at, how it signs in,
//! which server it reached last time and when, and its actions. It only shows the profile; changes
//! go through the form's dialog.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, rems,
};
use saveslot_core::{AuthMethod, ConnectionProfile, EnvTag, folders};

use super::{ConnectionManager, env_badge};
use crate::actions::*;
use crate::engine_icon::EngineIcon;
use crate::i18n::t;
use crate::keymap::context_of;
use crate::state::AppState;
use crate::theme::env_color;
use crate::ui;

/// The details panel takes this share of the window, within the bounds below, so on a wide
/// screen the facts get room instead of the list stretching across the whole window.
const PANEL_SHARE: f32 = 0.3;
const PANEL_MIN: f32 = 380.;
const PANEL_MAX: f32 = 520.;

pub(super) fn panel_width(window_width: f32) -> f32 {
    (window_width * PANEL_SHARE).clamp(PANEL_MIN, PANEL_MAX)
}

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

/// A titled group of facts in the panel.
struct Section {
    title: String,
    fields: Vec<Field>,
}

fn sections(p: &ConnectionProfile, last_used: Age) -> Vec<Section> {
    let mut out = Vec::new();
    if let Some(ddl) = &p.ddl {
        out.push(Section {
            title: t!("ddl-folder"),
            fields: vec![
                Field::new(
                    t!("connections-field-path"),
                    ddl.path.display().to_string(),
                    true,
                ),
                Field::new(
                    t!("connections-field-dialect"),
                    p.engine.display_name(),
                    false,
                ),
                Field::new(
                    t!("connections-field-schema"),
                    ddl.default_schema(p.engine),
                    false,
                ),
            ],
        });
    } else if !p.is_networked() {
        // A path, or "in memory".
        out.push(Section {
            title: t!("connections-section-file"),
            fields: vec![Field::new(t!("connections-field-file"), p.summary(), true)],
        });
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
        out.push(Section {
            title: t!("connections-section-server"),
            fields: vec![
                Field::new(t!("connections-field-host"), p.host.clone(), true),
                Field::new(t!("connections-field-port"), p.port.to_string(), false),
                Field::new(t!("connections-field-database"), p.database.clone(), false),
            ],
        });
        out.push(Section {
            title: t!("connections-section-access"),
            fields: vec![
                Field::new(t!("connections-field-user"), p.user.clone(), false),
                Field::new(t!("connections-field-sign-in"), sign_in, false),
                Field::new(t!("connections-field-tls"), p.tls.mode.as_str(), false),
                Field::new(t!("connections-field-route"), p.transport.label(), false),
            ],
        });
    }
    let mut activity = vec![Field::new(
        t!("connections-field-last-connected"),
        age_text(last_used),
        false,
    )];
    if let Some(f) = &p.folder {
        activity.push(Field::new(t!("connections-field-folder"), f.clone(), false));
    }
    out.push(Section {
        title: t!("connections-section-activity"),
        fields: activity,
    });
    out
}

impl ConnectionManager {
    pub(super) fn render_details(
        &self,
        p: &ConnectionProfile,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (muted, border, fg) = (
            cx.theme().muted_foreground,
            cx.theme().border,
            cx.theme().foreground,
        );
        let tile_bg = cx.theme().muted;
        let shown = folders::effective_color(p.color, p.folder.as_deref(), &self.folders);
        let st = cx.global::<AppState>();
        let last_server = st.last_server(p.id);
        let engine = p.engine_reached(last_server);
        let is_folder = p.ddl.is_some();
        let server: SharedString = if is_folder {
            t!("ddl-folder").into()
        } else {
            last_server
                .unwrap_or(engine.display_name())
                .to_owned()
                .into()
        };
        let last_used = age(now_secs(), st.last_used(p.id));
        let connecting = self.connecting.is_some();

        let accent = env_color(shown, cx);
        let header = h_flex()
            .gap(ui::space::MD)
            .items_start()
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(44.))
                    .rounded(ui::RADIUS)
                    .bg(accent.map_or(tile_bg, |c| crate::theme::tint(c, 0.16, cx)))
                    .border_1()
                    .border_color(accent.map_or(border, |c| crate::theme::edge(c, 0.5, cx)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(accent.unwrap_or(muted))
                    .child(EngineIcon::new(engine, rems(1.5))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(ui::space::XS)
                    .child(
                        // Names are often host names: two lines keep them readable in full.
                        div()
                            .line_clamp(2)
                            .text_size(ui::text::LG)
                            .font_semibold()
                            .text_color(fg)
                            .child(p.name.clone()),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(ui::space::SM)
                            .child(ui::caption(server, cx))
                            .children(env_badge(shown, cx.theme().background, cx))
                            .children(
                                // Nothing runs in a folder, so there is nothing to guard.
                                (p.read_only && !is_folder)
                                    .then(|| ui::badge(t!("connections-read-only"), muted, cx)),
                            ),
                    ),
            );

        // Say what the tag means before the user connects. Confirmation follows the profile's own
        // tag (as the dialogs check it), not one inherited from its folder.
        let notice = if is_folder {
            None
        } else if p.color == EnvTag::Prod {
            Some((
                IconName::TriangleAlert,
                cx.theme().danger,
                t!("connections-prod-notice"),
            ))
        } else if p.read_only {
            Some((IconName::Lock, muted, t!("connections-read-only-notice")))
        } else {
            None
        };
        let notice = notice.map(|(icon, color, text)| {
            h_flex()
                .items_start()
                .gap(ui::space::SM)
                .px(ui::space::MD)
                .py(ui::space::SM)
                .rounded(ui::RADIUS)
                .bg(crate::theme::tint(color, 0.08, cx))
                .border_1()
                .border_color(crate::theme::edge(color, 0.3, cx))
                .child(
                    Icon::new(icon)
                        .size_4()
                        .flex_shrink_0()
                        .mt(px(1.))
                        .text_color(color),
                )
                .child(div().flex_1().min_w_0().text_size(ui::text::SM).child(text))
        });

        let actions =
            v_flex()
                .gap(ui::space::SM)
                .child(
                    h_flex()
                        .gap(ui::space::SM)
                        .child(
                            Button::new("details-connect")
                                .flex_1()
                                .primary()
                                .icon(IconName::Play)
                                .label(t!("connections-connect"))
                                .loading(connecting)
                                .disabled(connecting)
                                .tooltip_with_action(
                                    t!("connections-connect-tip"),
                                    &Connect,
                                    context_of(&Connect),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.connect_selected(window, cx)
                                })),
                        )
                        .child(
                            Button::new("details-edit")
                                .outline()
                                .icon(IconName::Pencil)
                                .label(t!("connections-edit-button"))
                                .tooltip_with_action(
                                    t!("connections-edit-button"),
                                    &EditConnection,
                                    context_of(&EditConnection),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.edit_selected(window, cx)
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .gap(ui::space::XS)
                        .child(
                            ui::action_button(
                                "details-duplicate",
                                IconName::Copy,
                                t!("connections-duplicate"),
                                &DuplicateConnection,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| this.duplicate_selected(window, cx),
                            )),
                        )
                        .children(p.is_networked().then(|| {
                            ui::action_button(
                                "details-copy-string",
                                IconName::Link,
                                t!("connections-copy-string"),
                                &CopyConnectionString,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| this.copy_connection_string(window, cx),
                            ))
                        }))
                        .child(ui::spacer())
                        .child(
                            ui::action_button(
                                "details-delete",
                                IconName::Trash,
                                t!("connections-delete-button"),
                                &DeleteConnection,
                            )
                            .with_variant(crate::ui::destructive(cx))
                            .on_click(cx.listener(
                                |this, _, window, cx| this.confirm_delete_selected(window, cx),
                            )),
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
        let pair = |left: AnyElement, right: AnyElement| {
            h_flex()
                .gap(ui::space::LG)
                .child(left)
                .child(right)
                .into_any_element()
        };
        let blank = || div().flex_1().into_any_element();
        let mut groups = v_flex().gap(ui::space::LG);
        for section in sections(p, last_used) {
            let mut rows: Vec<AnyElement> = Vec::new();
            let mut pending: Option<Field> = None;
            for f in section.fields {
                if f.wide {
                    if let Some(left) = pending.take() {
                        rows.push(pair(field(left).into_any_element(), blank()));
                    }
                    rows.push(field(f).into_any_element());
                } else if let Some(left) = pending.take() {
                    rows.push(pair(
                        field(left).into_any_element(),
                        field(f).into_any_element(),
                    ));
                } else {
                    pending = Some(f);
                }
            }
            if let Some(left) = pending {
                rows.push(pair(field(left).into_any_element(), blank()));
            }
            groups = groups.child(
                v_flex()
                    .gap(ui::space::SM)
                    .child(
                        div()
                            .text_size(ui::text::XS)
                            .font_semibold()
                            .text_color(muted)
                            .child(section.title.to_uppercase()),
                    )
                    .child(
                        v_flex()
                            .gap(ui::space::MD)
                            .p(ui::space::MD)
                            .rounded(ui::RADIUS)
                            .bg(tile_bg.opacity(0.4))
                            .border_1()
                            .border_color(border)
                            .children(rows),
                    ),
            );
        }

        let hint = |label: String, action: &dyn gpui_kit::Action| {
            ui::shortcut_hint(label, action, window, cx)
        };
        let hints = v_flex()
            .gap(ui::space::XS)
            .pt(ui::space::MD)
            .border_t_1()
            .border_color(border)
            .child(hint(t!("connections-connect"), &Connect))
            .child(hint(t!("connections-edit-button"), &EditConnection))
            .child(hint(t!("connections-duplicate"), &DuplicateConnection))
            .child(hint(t!("connections-delete-button"), &DeleteConnection))
            .child(hint(t!("connections-next"), &SelectNextConnection));

        v_flex()
            .id("connection-details")
            .flex_shrink_0()
            .w(px(panel_width(f32::from(window.viewport_size().width))))
            .h_full()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(border)
            .bg(cx.theme().sidebar)
            .p(ui::space::XL)
            .gap(ui::space::LG)
            .child(header)
            .children(notice)
            .child(actions)
            .child(groups)
            .child(ui::spacer())
            .child(hints)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use saveslot_core::{ConnectionProfile, DdlSettings, DuckDbSettings, SqliteSettings};

    use super::{Age, age, panel_width, sections};

    #[test]
    fn the_panel_grows_with_the_window_within_its_bounds() {
        assert_eq!(panel_width(800.), 380.);
        assert!((panel_width(1600.) - 480.).abs() < 0.01);
        assert_eq!(panel_width(4000.), 520.);
    }

    #[test]
    fn a_server_profile_groups_its_facts_and_a_file_profile_shows_only_the_file() {
        let mut server = ConnectionProfile::new("db");
        server.folder = Some("team".into());
        let shape = |p: &ConnectionProfile| {
            sections(p, Age::Never)
                .iter()
                .map(|s| s.fields.len())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            shape(&server),
            [3, 4, 2],
            "server, access, activity with folder"
        );
        let file = ConnectionProfile::sqlite("local", SqliteSettings::new("/tmp/x.db"));
        assert_eq!(shape(&file), [1, 1], "file, activity");
        let memory = ConnectionProfile::duckdb("scratch", DuckDbSettings::in_memory());
        assert_eq!(shape(&memory), [1, 1], "where the data is, activity");
        assert_eq!(
            sections(&memory, Age::Never)[0].fields[0].value.as_ref(),
            "in memory"
        );
        let folder = ConnectionProfile::ddl_folder(
            "Shop schema",
            server.engine,
            DdlSettings {
                path: "/code/shop/db".into(),
                schema: None,
                read_first: Vec::new(),
            },
        );
        assert_eq!(shape(&folder), [3, 1], "folder, activity");
        let shown: Vec<String> = sections(&folder, Age::Never)
            .iter()
            .flat_map(|s| s.fields.iter().map(|f| f.value.to_string()))
            .collect();
        assert_eq!(shown[..3], ["/code/shop/db", "PostgreSQL", "public"]);
    }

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
