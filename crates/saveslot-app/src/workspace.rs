//! Placeholder workspace: sidebar + resizable main area + tab bar + status bar.

use gpui_kit::assets::IconName;
use gpui_kit::component::label::Label;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, h_flex, h_resizable, resizable_panel, v_flex};
use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Window,
    div, px,
};

use crate::keymap::CTX_WORKSPACE;

pub struct Workspace;

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let tree_row = |icon: IconName, text: &'static str, indent: f32| {
            h_flex()
                .gap_2()
                .pl(px(indent))
                .py_1()
                .child(Icon::new(icon))
                .child(Label::new(text))
        };
        let sidebar = v_flex()
            .size_full()
            .p_2()
            .child(tree_row(IconName::Database, "postgres", 0.))
            .child(tree_row(IconName::Folder, "public", 16.))
            .child(tree_row(IconName::Table, "users", 32.))
            .child(tree_row(IconName::Eye, "active_users (view)", 32.))
            .child(tree_row(IconName::KeyRound, "users_pkey", 48.));
        let main = v_flex()
            .size_full()
            .child(
                TabBar::new("tabs")
                    .selected_index(0)
                    .child(Tab::new().label("users"))
                    .child(Tab::new().label("query 1")),
            )
            .child(
                div().flex_1().p_4().child(
                    Label::new("Table data and the SQL editor arrive in Phases 3 and 4.")
                        .text_color(muted),
                ),
            );
        v_flex()
            .key_context(CTX_WORKSPACE)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                h_resizable("workspace-split")
                    .child(resizable_panel().size(px(260.)).child(sidebar))
                    .child(resizable_panel().child(main)),
            )
            .child(
                StatusBar::new()
                    .left("Connected: Local Postgres")
                    .right("Esc: back to connections"),
            )
    }
}
