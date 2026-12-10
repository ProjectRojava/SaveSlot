//! The design system's shared pieces (ADR-032): spacing and type tokens, and the few builders every
//! screen uses for its chrome — toolbars, icon buttons with tooltips, separators, badges, empty
//! states. Screens compose these instead of picking paddings, heights and button styles locally, so
//! the same kind of control looks and behaves the same everywhere.
//!
//! Sizes are in rems where text is involved, so the interface scale setting (which sets the rem
//! size) applies to them; hairlines and fixed chrome heights are pixels.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Action, Animation, AnimationExt as _, AnyElement, App, Div, ElementId, Hsla, Image,
    ImageFormat, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, SharedString,
    Stateful, Styled as _, Window, div, img, px, rems,
};

/// Spacing scale (4 px grid). Use these instead of ad-hoc paddings and gaps.
pub mod space {
    use gpui_kit::{Pixels, px};
    pub const XS: Pixels = px(4.);
    pub const SM: Pixels = px(8.);
    pub const MD: Pixels = px(12.);
    pub const LG: Pixels = px(16.);
    pub const XL: Pixels = px(24.);
}

/// Type scale relative to the interface font (`theme::BASE_FONT_PX`, 14 px at 100 %): 11, 12, 13,
/// 15 and 18 px. Plain labels use the base size.
pub mod text {
    use gpui_kit::{Rems, rems};
    /// Badges, keyboard hints, status bar.
    pub const XS: Rems = rems(11. / 14.);
    /// Secondary lines, captions, table footers.
    pub const SM: Rems = rems(12. / 14.);
    /// Dense body text: tabs, toolbars, panel rows.
    pub const MD: Rems = rems(13. / 14.);
    /// Section and panel titles.
    pub const LG: Rems = rems(15. / 14.);
    /// Empty-state and dialog headlines.
    pub const XL: Rems = rems(18. / 14.);
}

/// Height of a toolbar row (title-bar content, editor toolbar, grid toolbar).
pub const TOOLBAR_HEIGHT: Pixels = px(38.);
/// Height of a tab strip (workspace tabs, sub-view tabs, result tabs).
pub const TAB_HEIGHT: Pixels = px(32.);
/// Height of the status bar and footers under grids.
pub const FOOTER_HEIGHT: Pixels = px(26.);
/// Corner radius of controls (buttons, inputs, popovers); panels stay square (ADR-032).
pub const RADIUS: Pixels = px(crate::theme::CONTROL_RADIUS as f32);

/// A toolbar row: fixed height, horizontal padding, items centred and spaced on the grid, a hairline
/// below. Content and order are up to the screen; use [`separator`] between groups.
pub fn toolbar(cx: &App) -> Div {
    h_flex()
        .flex_shrink_0()
        .h(TOOLBAR_HEIGHT)
        .px(space::SM)
        .gap(space::XS)
        .items_center()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
}

/// A thin vertical rule between toolbar groups.
pub fn separator(cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .w(px(1.))
        .h(px(18.))
        .mx(space::XS)
        .bg(cx.theme().border)
}

/// A flexible gap that pushes the following items to the end of a row.
pub fn spacer() -> Div {
    div().flex_1().min_w(px(0.))
}

/// An icon-only toolbar button. Every icon button has a tooltip: the icon alone is not a label.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tooltip: impl Into<SharedString>,
) -> Button {
    let tooltip = tooltip.into();
    Button::new(id)
        .ghost()
        .small()
        .icon(icon)
        .accessibility_label(tooltip.clone())
        .tooltip(tooltip)
}

/// An icon-only button whose tooltip also shows the keyboard shortcut of `action`.
pub fn action_button(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    tooltip: impl Into<SharedString>,
    action: &dyn Action,
) -> Button {
    let tooltip = tooltip.into();
    Button::new(id)
        .ghost()
        .small()
        .icon(icon)
        .accessibility_label(tooltip.clone())
        .tooltip_with_action(tooltip, action, None)
}

/// A muted caption (secondary text next to a control or under a title).
pub fn caption(text: impl Into<SharedString>, cx: &App) -> Label {
    Label::new(text)
        .text_size(text::SM)
        .text_color(cx.theme().muted_foreground)
}

/// A small coloured badge (environment tag, counts, states): tinted fill, coloured text.
pub fn badge(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_shrink_0()
        .px(px(6.))
        .py(px(1.))
        .rounded(RADIUS)
        .bg(color.opacity(0.18))
        .text_color(color)
        .text_size(text::XS)
        .child(text.into())
}

/// A count shown after a tab label ("Problems 3"); nothing when zero.
pub fn count(n: usize, cx: &App) -> Option<Div> {
    (n > 0).then(|| {
        div()
            .flex_shrink_0()
            .px(px(5.))
            .rounded(RADIUS)
            .bg(cx.theme().muted)
            .text_color(cx.theme().muted_foreground)
            .text_size(text::XS)
            .child(n.to_string())
    })
}

/// A PNG from `assets/`, decoded once: GPUI caches the decoded image by the id the `Image` gets
/// from its bytes.
macro_rules! embedded_png {
    ($name:ident, $file:literal) => {
        static $name: LazyLock<Arc<Image>> = LazyLock::new(|| {
            Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!(concat!("../assets/", $file)).to_vec(),
            ))
        });
    };
}

// Rendered from `packaging/icons/saveslot-pixel-*.svg` by `scripts/make-icons.sh`, at twice the
// size they are shown at so they stay sharp on high-density screens. The SVGs are not drawn
// directly: GPUI rasterises an SVG at its own tiny size and scales that up, which blurs pixel art.
embedded_png!(LOGO, "logo.png");
embedded_png!(LOGO_DARK, "logo-dark.png");
embedded_png!(LOGO_IDLE, "logo-idle.png");
embedded_png!(LOGO_IDLE_DARK, "logo-idle-dark.png");
embedded_png!(BUSY_LIGHT, "busy-light.png");
embedded_png!(BUSY_IDLE_LIGHT, "busy-idle-light.png");
embedded_png!(BUSY_LIGHT_LARGE, "busy-light-large.png");
embedded_png!(BUSY_IDLE_LIGHT_LARGE, "busy-idle-light-large.png");
embedded_png!(BUSY_DARK, "busy-dark.png");
embedded_png!(BUSY_IDLE_DARK, "busy-idle-dark.png");
embedded_png!(BUSY_DARK_LARGE, "busy-dark-large.png");
embedded_png!(BUSY_IDLE_DARK_LARGE, "busy-idle-dark-large.png");

/// The SaveSlot logo (mark and name) `width` wide, in the variant that reads on the current theme:
/// the light one uses dark ink, the dark one cream.
pub fn logo(width: Pixels, cx: &App) -> impl IntoElement + use<> {
    let image = if crate::theme::is_dark(cx) {
        &LOGO_DARK
    } else {
        &LOGO
    };
    // The art is 54 x 20 pixels.
    img(Arc::clone(image)).w(width).h(width * (20. / 54.))
}

/// [`logo`] with its cursor blinking, like a save screen waiting for a choice: for the welcome
/// screen. Same rhythm as [`busy_logo`], on for the first half of each second.
pub fn welcome_logo(width: Pixels, cx: &App) -> Div {
    let (idle, full) = if crate::theme::is_dark(cx) {
        (&LOGO_IDLE_DARK, &LOGO_DARK)
    } else {
        (&LOGO_IDLE, &LOGO)
    };
    blinking("welcome-logo-blink", idle, full, width, width * (20. / 54.))
}

/// `idle` (the art without its cursor) with `full` shown over it for the first half of every
/// second, so only the cursor appears to blink.
fn blinking(
    id: &'static str,
    idle: &Arc<Image>,
    full: &Arc<Image>,
    width: Pixels,
    height: Pixels,
) -> Div {
    div()
        .relative()
        .flex_shrink_0()
        .w(width)
        .h(height)
        .child(img(Arc::clone(idle)).size_full())
        .child(
            img(Arc::clone(full))
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .with_animation(
                    id,
                    Animation::new(Duration::from_secs(1)).repeat(),
                    |frame, phase| frame.opacity(if phase < 0.5 { 1. } else { 0. }),
                ),
        )
}

/// The logo with a blinking cursor, `size` square: the sign that SaveSlot is waiting for a server.
/// It blinks once a second, on for the first half and off for the second, like the animated SVGs it
/// is rendered from, in the variant that reads on the current theme (dark ink on light, cream ink on
/// dark). Use 24 px (toolbars, bars) or 48 px (a whole view loading): those are the sizes the frames
/// are drawn for, and the only ones that stay sharp.
pub fn busy_logo(size: Pixels, cx: &App) -> Div {
    let large = size > px(36.);
    let (idle, busy) = match (crate::theme::is_dark(cx), large) {
        (false, false) => (&BUSY_IDLE_LIGHT, &BUSY_LIGHT),
        (false, true) => (&BUSY_IDLE_LIGHT_LARGE, &BUSY_LIGHT_LARGE),
        (true, false) => (&BUSY_IDLE_DARK, &BUSY_DARK),
        (true, true) => (&BUSY_IDLE_DARK_LARGE, &BUSY_DARK_LARGE),
    };
    blinking("busy-logo-blink", idle, busy, size, size)
}

/// A view that is still loading: the blinking logo with what is being read, centred in the area.
pub fn loading(label: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            v_flex()
                .items_center()
                .gap(space::SM)
                .child(busy_logo(px(48.), cx))
                .child(caption(label, cx)),
        )
}

/// [`loading`] for a part of a view that sits among other content (a block of figures being read).
pub fn loading_inline(label: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .gap(space::SM)
        .child(busy_logo(px(24.), cx))
        .child(caption(label, cx))
}

/// A centred empty state: icon, headline, one line of guidance, then actions (usually one primary
/// button and keyboard hints).
pub fn empty_state(
    icon: impl Into<Icon>,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Div {
    let icon = icon.into().size(px(40.));
    empty_state_with_art(
        div()
            .text_color(cx.theme().muted_foreground.opacity(0.7))
            .child(icon),
        title,
        body,
        actions,
        cx,
    )
}

/// [`empty_state`] with any element in place of the icon, for the welcome screens that show the
/// logo.
pub fn empty_state_with_art(
    art: impl IntoElement,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            v_flex()
                .max_w(rems(28.))
                .items_center()
                .gap(space::SM)
                .p(space::XL)
                .child(div().mb(space::XS).child(art))
                .child(
                    Label::new(title)
                        .text_size(text::XL)
                        .text_color(cx.theme().foreground),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(text::MD)
                        .text_color(muted)
                        .child(body.into()),
                )
                .child(
                    h_flex()
                        .mt(space::SM)
                        .gap(space::SM)
                        .flex_wrap()
                        .justify_center()
                        .children(actions),
                ),
        )
}

/// "Label   Ctrl+N" line for empty states: what a shortcut does and its keys.
pub fn shortcut_hint(
    label: impl Into<SharedString>,
    action: &dyn Action,
    window: &Window,
    cx: &App,
) -> Div {
    shortcut_hint_in(label, action, None, window, cx)
}

/// [`shortcut_hint`] for a binding of the key context `context` (a `CTX_*` constant). The keys are
/// then found from the very first frame, before focus has been resolved.
pub fn shortcut_hint_in(
    label: impl Into<SharedString>,
    action: &dyn Action,
    context: Option<&str>,
    window: &Window,
    cx: &App,
) -> Div {
    let keys = gpui_kit::component::kbd::Kbd::binding_for_action(action, context, window);
    h_flex()
        .gap(space::SM)
        .text_size(text::SM)
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
        .children(keys)
}

/// A tab of a secondary strip (result tabs, a table's Data / Structure / DDL / Info): icon and
/// label, underlined in the accent colour when selected. The caller adds the click handler.
pub fn strip_tab(
    id: impl Into<ElementId>,
    icon: impl Into<Icon>,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = cx.theme();
    h_flex()
        .id(id)
        .relative()
        .flex_shrink_0()
        .h_full()
        .px(space::MD)
        .gap(space::XS)
        .cursor_pointer()
        .text_size(text::MD)
        .map(|el| {
            let (fg, hover) = (t.foreground, t.list_hover);
            if selected {
                el.text_color(t.foreground).child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(2.))
                        .bg(t.primary),
                )
            } else {
                el.text_color(t.muted_foreground)
                    .hover(move |s| s.text_color(fg).bg(hover))
            }
        })
        .child(Icon::new(icon).size_3p5())
        .child(label.into())
}
