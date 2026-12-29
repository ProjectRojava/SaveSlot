//! The rows of the connection list: folders as coloured headers with tree lines down to what they
//! hold, connections under them, and drag and drop to move either into a folder. Which rows exist
//! and how the lines run is decided in `saveslot_core::folders`.

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, px, rems,
};
use saveslot_core::folders::{self, Row};
use saveslot_core::{EngineKind, EnvTag};
use uuid::Uuid;

use super::{ConnectionManager, SelectedBg as _, details, env_badge};
use crate::actions::*;
use crate::engine_icon::EngineIcon;
use crate::i18n::t;
use crate::state::AppState;
use crate::theme::{env_color, folder_color};
use crate::ui;

/// Width of one level of the tree; the line runs down its middle.
const LEVEL: f32 = 28.;
const FOLDER_HEIGHT: f32 = 40.;
const PROFILE_HEIGHT: f32 = 48.;

/// What is being dragged; also the picture that follows the pointer.
#[derive(Clone)]
pub(super) enum Dragged {
    Profile {
        id: Uuid,
        name: SharedString,
        engine: EngineKind,
    },
    Folder {
        path: String,
    },
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (icon, label) = match self {
            Self::Profile { name, engine, .. } => (
                EngineIcon::new(*engine, rems(1.)).into_any_element(),
                name.clone(),
            ),
            Self::Folder { path } => (
                Icon::new(IconName::Folder).size_4().into_any_element(),
                folders::leaf(path).to_owned().into(),
            ),
        };
        h_flex()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::SM)
            .rounded(ui::RADIUS)
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().primary)
            .text_color(cx.theme().foreground)
            .text_size(ui::text::MD)
            .child(icon)
            .child(label)
    }
}

/// The vertical lines left of a row: one column per ancestor, in that folder's colour. The last
/// column also reaches across to the row, and stops halfway when nothing follows in the folder.
fn tree_lines(colors: &[Hsla], continues: &[bool], height: f32) -> impl IntoElement {
    let depth = colors.len();
    h_flex()
        .flex_shrink_0()
        .h(px(height))
        .children(colors.iter().zip(continues).enumerate().map(
            move |(level, (color, &goes_on))| {
                let elbow = level + 1 == depth;
                let line = color.opacity(0.7);
                div()
                    .relative()
                    .w(px(LEVEL))
                    .h(px(height))
                    .children((goes_on || elbow).then(|| {
                        div()
                            .absolute()
                            .left(px(LEVEL / 2. - 1.))
                            .top(px(0.))
                            .w(px(2.))
                            .h(px(if goes_on { height } else { height / 2. }))
                            .bg(line)
                    }))
                    .children(elbow.then(|| {
                        div()
                            .absolute()
                            .left(px(LEVEL / 2.))
                            .top(px(height / 2. - 1.))
                            .w(px(LEVEL / 2.))
                            .h(px(2.))
                            .bg(line)
                    }))
            },
        ))
}

impl ConnectionManager {
    /// A folder's colour: its environment colour when it has one, else one of its own.
    fn color_of_folder(&self, path: &str, paths: &[String], cx: &gpui_kit::App) -> Hsla {
        self.folders
            .iter()
            .find(|f| f.path == path)
            .and_then(|f| f.color)
            .and_then(|tag| env_color(tag, cx))
            .unwrap_or_else(|| folder_color(paths.iter().position(|p| p == path).unwrap_or(0), cx))
    }

    pub(super) fn render_rows(&self, tree: Vec<Row>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let paths: Vec<String> = folders::all_paths(&self.profiles, &self.folders)
            .into_iter()
            .collect();
        let guides = folders::tree_guides(&tree);
        let now = details::now_secs();
        let pixel = crate::theme::is_pixel(cx);
        // The colours of the folders the current row is inside, outermost first.
        let mut inside: Vec<Hsla> = Vec::new();
        tree.into_iter()
            .zip(guides)
            .enumerate()
            .map(|(n, (row, continues))| match row {
                Row::Folder {
                    path,
                    depth,
                    count,
                    collapsed,
                } => {
                    inside.truncate(depth);
                    let color = self.color_of_folder(&path, &paths, cx);
                    let element = self
                        .render_folder(n, path, depth, count, collapsed, color, cx)
                        .into_any_element();
                    let line = h_flex()
                        .w_full()
                        // Top-level folders stand apart; inside one, the lines must not break.
                        .child(tree_lines(&inside, &continues, FOLDER_HEIGHT))
                        .child(element);
                    inside.push(color);
                    div()
                        .px(ui::space::SM)
                        .pt(px(if depth == 0 { 8. } else { 0. }))
                        .child(line)
                        .into_any_element()
                }
                Row::Profile { index, depth } => {
                    inside.truncate(depth);
                    let row = self.render_profile(index, now, cx).into_any_element();
                    h_flex()
                        .w_full()
                        .px(ui::space::SM)
                        // Save slots stand 4 px apart in the pixel themes.
                        .when(pixel, |el| el.pb(ui::space::XS))
                        .child(tree_lines(&inside, &continues, PROFILE_HEIGHT))
                        .child(row)
                        .into_any_element()
                }
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_folder(
        &self,
        n: usize,
        path: String,
        depth: usize,
        count: usize,
        collapsed: bool,
        color: Hsla,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let own = self
            .folders
            .iter()
            .find(|f| f.path == path)
            .and_then(|f| f.color)
            .unwrap_or(EnvTag::None);
        let is_sel = self.selected_folder.as_deref() == Some(path.as_str());
        let drop_bg = crate::theme::tint(color, 0.35, cx);
        let tint = crate::theme::tint(color, if depth == 0 { 0.16 } else { 0.09 }, cx);
        let hover_tint = crate::theme::tint(color, 0.24, cx);
        let folder_backdrop = cx.theme().background.blend(tint);
        let [click, select, add, sub, into] = std::array::from_fn(|_| path.clone());
        h_flex()
            .id(("folder", n))
            .role(gpui_kit::Role::ListItem)
            .aria_label(t!("connections-folder-named", name = folders::leaf(&path)))
            .aria_selected(is_sel)
            .aria_expanded(!collapsed)
            .test_support()
            .flex_1()
            .min_w_0()
            .h(px(FOLDER_HEIGHT))
            .gap(ui::space::SM)
            .pl(ui::space::SM)
            .pr(ui::space::SM)
            .rounded(ui::radius(cx))
            .border(ui::border_width(cx))
            .border_color(crate::theme::edge(
                color,
                if is_sel { 0.9 } else { 0.25 },
                cx,
            ))
            // Every folder has a full edge there, so the selected one has a thicker one.
            .when(is_sel && crate::theme::is_high_contrast(cx), |el| {
                el.border_2()
            })
            .bg(tint)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_tint))
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .size_4()
                .text_color(color),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(26.))
                    .rounded(ui::RADIUS)
                    .bg(color)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(cx.theme().background)
                    .child(
                        Icon::new(if collapsed {
                            IconName::Folder
                        } else {
                            IconName::FolderOpen
                        })
                        .size_4(),
                    ),
            )
            .child(
                div().min_w_0().truncate().child(
                    Label::new(folders::leaf(&path).to_owned())
                        .text_size(ui::text::LG)
                        .font_semibold(),
                ),
            )
            .child(ui::caption(t!("connections-folder-count", n = count), cx))
            .children(env_badge(own, folder_backdrop, cx))
            .child(ui::spacer())
            .child(
                Button::new(("folder-add", n))
                    .xsmall()
                    .ghost()
                    .icon(IconName::Plus)
                    .text_color(muted)
                    .tooltip(t!("connections-new-in-folder"))
                    .accessibility_label(t!("connections-new-in-folder"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.new_connection_in(add.clone(), window, cx);
                    })),
            )
            .child(
                Button::new(("folder-sub", n))
                    .xsmall()
                    .ghost()
                    .icon(IconName::FolderPlus)
                    .text_color(muted)
                    .tooltip(t!("connections-new-subfolder"))
                    .accessibility_label(t!("connections-new-subfolder"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.selected_folder = Some(sub.clone());
                        this.new_folder(window, cx);
                    })),
            )
            .on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_folder(&click, cx)),
            )
            .on_mouse_down(
                gpui_kit::MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    // The context menu acts on the folder under the pointer.
                    this.selected_folder = Some(select.clone());
                    cx.notify();
                }),
            )
            .on_drag(Dragged::Folder { path }, drag_preview)
            .drag_over::<Dragged>(move |s, _, _, _| s.bg(drop_bg))
            .on_drop(cx.listener(move |this, what: &Dragged, window, cx| {
                this.drop_into(what, Some(&into), window, cx)
            }))
            .context_menu(|menu, _, _| {
                menu.menu(t!("connections-new-subfolder"), Box::new(NewFolder))
                    .menu(t!("connections-rename-folder"), Box::new(RenameFolder))
                    .menu(t!("connections-folder-colour"), Box::new(CycleFolderColor))
                    .separator()
                    .menu(t!("connections-delete-folder"), Box::new(DeleteFolder))
            })
    }

    fn render_profile(&self, i: usize, now: u64, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let (selected_bg, hover_bg) = (cx.theme().list_active, cx.theme().list_hover);
        let drop_bg = crate::theme::tint(cx.theme().primary, 0.2, cx);
        let pixel = crate::theme::is_pixel(cx);
        let (primary, border, tile_bg) =
            (cx.theme().primary, cx.theme().border, cx.theme().secondary);
        let p = &self.profiles[i];
        let shown = folders::effective_color(p.color, p.folder.as_deref(), &self.folders);
        let is_sel = self.selected == Some(i);
        // What the badges inside the row sit on: the list, plus the selection tint. The row's own
        // corners are notched against the list alone.
        let badge_backdrop = if is_sel {
            cx.theme().background.blend(selected_bg)
        } else {
            cx.theme().background
        };
        // The environment colour runs down the row's leading edge, like a tab marker.
        let stripe = div()
            .flex_shrink_0()
            .w(px(3.))
            .h(px(28.))
            .rounded(ui::radius(cx))
            .bg(env_color(shown, cx).unwrap_or(cx.theme().transparent));
        let st = cx.global::<AppState>();
        let used = details::age(now, st.last_used(p.id));
        // Which server it reached last time, so similar names are told apart at a glance.
        let is_folder = p.ddl.is_some();
        let server = if is_folder {
            Some(t!("ddl-folder"))
        } else {
            st.last_server(p.id).map(str::to_owned)
        };
        let engine = p.engine_reached(st.last_server(p.id));
        let networked = p.is_networked();
        // Name, environment and read-only together on the first line, the address under it; both
        // cut with an ellipsis rather than pushing the time away.
        let title = h_flex()
            .min_w_0()
            .gap(ui::space::SM)
            .child(div().min_w_0().truncate().child(p.name.clone()))
            .children(env_badge(shown, badge_backdrop, cx))
            .children(self.is_shared(p.id).then(|| {
                ui::badge_on(
                    t!("connections-workspace-badge"),
                    cx.theme().info,
                    badge_backdrop,
                    cx,
                )
            }))
            .children((p.read_only && !is_folder).then(|| {
                Icon::new(IconName::Lock)
                    .size_3()
                    .flex_shrink_0()
                    .text_color(muted)
            }));
        // Dropping on a connection means "next to it", so the whole folder body is a target.
        let folder = p.folder.clone();
        let dragged = Dragged::Profile {
            id: p.id,
            name: p.name.clone().into(),
            engine,
        };
        let row = h_flex()
            .id(("conn", i))
            // Without a role and a name a screen reader skips the whole row.
            .role(gpui_kit::Role::ListItem)
            .aria_label(format!("{}, {}", p.name, p.summary()))
            .aria_selected(is_sel)
            .test_support()
            .flex_1()
            .min_w_0()
            .h(px(PROFILE_HEIGHT))
            .gap(ui::space::MD)
            .pl(ui::space::SM)
            .pr(ui::space::MD)
            .rounded(ui::radius(cx))
            // A save slot in the pixel themes: a bordered box, primary when selected.
            .when(pixel, |el| {
                el.border(ui::border_width(cx))
                    .border_color(if is_sel { primary } else { border })
            })
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .when_selected(is_sel, selected_bg)
            .child(stripe)
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(muted)
                    // The engine's picture: a tile in the pixel themes.
                    .when(pixel, |el| {
                        el.size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(tile_bg)
                    })
                    .child(EngineIcon::new(engine, rems(1.5))),
            )
            .child(
                v_flex().flex_1().min_w_0().child(title).child(
                    div()
                        .truncate()
                        .text_size(ui::text::SM)
                        .text_color(muted)
                        .child(p.summary()),
                ),
            )
            .child(
                v_flex()
                    .flex_shrink_0()
                    .items_end()
                    .gap(px(2.))
                    .text_size(ui::text::SM)
                    .text_color(muted)
                    .children(server.map(|s| div().child(s)))
                    .child(details::age_text(used)),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                this.selected = Some(i);
                this.selected_folder = None;
                if ev.click_count() >= 2 {
                    this.connect_selected(window, cx);
                }
                cx.notify();
            }))
            .on_mouse_down(
                gpui_kit::MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    this.selected = Some(i);
                    cx.notify();
                }),
            )
            .on_drag(dragged, drag_preview)
            .drag_over::<Dragged>(move |s, _, _, _| s.bg(drop_bg))
            .on_drop(cx.listener(move |this, what: &Dragged, window, cx| {
                this.drop_into(what, folder.as_deref(), window, cx)
            }))
            .context_menu(move |menu, _, _| {
                menu.menu(t!("connections-connect"), Box::new(Connect))
                    .menu(t!("connections-edit"), Box::new(EditConnection))
                    .menu(t!("connections-duplicate"), Box::new(DuplicateConnection))
                    .when(networked, |menu| {
                        menu.menu(
                            t!("connections-copy-string"),
                            Box::new(CopyConnectionString),
                        )
                    })
                    .menu(t!("connections-move"), Box::new(MoveToFolder))
                    .separator()
                    .menu(t!("connections-delete"), Box::new(DeleteConnection))
            });
        // The wrapper takes the row's place in the line: it grows, the row fills it.
        let wrapper = h_flex().flex_1().min_w_0();
        ui::notch_bordered(row, wrapper, cx.theme().background, cx)
    }

    /// Move what was dragged into the folder `target` (`None`: out of all folders).
    pub(super) fn drop_into(
        &mut self,
        what: &Dragged,
        target: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let moved = match what {
            Dragged::Profile { id, .. } => {
                self.move_profile(*id, target.map(str::to_owned), cx);
                Ok(())
            }
            Dragged::Folder { path } => self.move_folder_into(path, target, cx),
        };
        if let Err(why) = moved {
            crate::notify::notify(
                window,
                cx,
                crate::notify::Notice::new(
                    crate::notify::Severity::Warning,
                    "Folder not moved",
                    why,
                ),
            );
        }
    }

    pub(crate) fn move_profile(
        &mut self,
        id: Uuid,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.profiles.iter().position(|p| p.id == id) else {
            return;
        };
        // A folder known only from its connections would vanish with the last one: keep it.
        if let Some(old) = self.profiles[i].folder.clone() {
            folders::add_folder(&mut self.folders, &old);
        }
        if let Some(t) = &target {
            self.collapsed.remove(t);
        }
        self.profiles[i].folder = target;
        self.selected = Some(i);
        self.selected_folder = None;
        self.persist(cx);
        cx.notify();
    }

    pub(crate) fn move_folder_into(
        &mut self,
        from: &str,
        target: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let name = folders::leaf(from);
        let to = match target {
            Some(t) => format!("{t}/{name}"),
            None => name.to_owned(),
        };
        // Dropped on itself or on the folder it is already in: nothing to do.
        if to == from || target == Some(from) {
            return Ok(());
        }
        let parent = folders::parent(from).map(str::to_owned);
        self.rename_folder(from, &to, cx)?;
        if let Some(p) = parent {
            folders::add_folder(&mut self.folders, &p);
            self.persist(cx);
        }
        if let Some(t) = target {
            self.collapsed.remove(t);
        }
        Ok(())
    }
}

fn drag_preview(
    what: &Dragged,
    _: gpui_kit::Point<gpui_kit::Pixels>,
    _: &mut Window,
    cx: &mut App,
) -> gpui_kit::Entity<Dragged> {
    cx.new(|_| what.clone())
}
