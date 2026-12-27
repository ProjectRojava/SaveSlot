//! The design system's shared pieces (ADR-032): spacing and type tokens, and the few builders every
//! screen uses for its chrome — toolbars, icon buttons with tooltips, separators, badges, empty
//! states. Screens compose these instead of picking paddings, heights and button styles locally, so
//! the same kind of control looks and behaves the same everywhere.
//!
//! Sizes are in rems where text is involved, so the interface scale setting (which sets the rem
//! size) applies to them; hairlines and fixed chrome heights are pixels.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::button::{ButtonCustomVariant, ButtonVariant};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Action, AnyElement, App, Div, ElementId, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Rems, SharedString, Stateful, Styled as _, Window, div, px, rems,
};

use saveslot_core::keymap::Keys;

use crate::anim::{self, Art};
use crate::keymap::context_of;
use crate::notify::Severity;

/// Family name of the bundled pixel font (Departure Mono, OFL 1.1).
pub const PIXEL_FONT: &str = "Departure Mono";

pub(crate) const DEPARTURE_MONO: &[u8] =
    include_bytes!("../assets/fonts/DepartureMono-Regular.otf");

/// Registers the bundled pixel font. A failure only costs the font, so it is logged, not fatal.
pub fn load_fonts(cx: &mut App) {
    if let Err(e) = cx
        .text_system()
        .add_fonts(vec![std::borrow::Cow::Borrowed(DEPARTURE_MONO)])
    {
        tracing::warn!(error = %e, "could not load the pixel font");
    }
}

/// A short SaveSlot label in the pixel font (11 px) when the pixel labels are on.
pub fn label_font<E: gpui_kit::Styled>(el: E, cx: &App) -> E {
    if crate::theme::pixel_labels(cx) {
        el.font_family(PIXEL_FONT).text_size(text::XS)
    } else {
        el
    }
}

/// How wide one line of `text` is in the UI font.
pub fn text_width(text: &str, size: Rems, window: &Window, cx: &App) -> Pixels {
    let mut style = window.text_style();
    style.font_family = cx.theme().font_family.clone();
    let run = style.to_run(text.len());
    window
        .text_system()
        .shape_line(
            text.to_owned().into(),
            size.to_pixels(window.rem_size()),
            &[run],
            None,
        )
        .width
}

/// Names and values from the user or the server, and sentences, in the UI font even inside a
/// surface set in the label font (the status bar). Popovers take the text style of the place they
/// open from, so their content needs it too.
pub fn data_font<E: gpui_kit::Styled>(el: E, cx: &App) -> E {
    el.font_family(cx.theme().font_family.clone())
}

/// A heading in the pixel font (22 px) when the pixel labels are on.
pub fn heading_font<E: gpui_kit::Styled>(el: E, cx: &App) -> E {
    if crate::theme::pixel_labels(cx) {
        el.font_family(PIXEL_FONT).text_size(rems(22. / 14.))
    } else {
        el
    }
}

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
/// Height of a tab strip (main window tabs, sub-view tabs, result tabs).
pub const TAB_HEIGHT: Pixels = px(32.);
/// Height of the status bar and footers under grids.
pub const FOOTER_HEIGHT: Pixels = px(26.);
/// Corner radius of SaveSlot-drawn surfaces: square in the pixel themes.
pub fn radius(cx: &App) -> Pixels {
    if crate::theme::is_pixel(cx) {
        px(0.)
    } else {
        RADIUS
    }
}

/// Corner radius of controls (buttons, inputs, popovers); panels stay square (ADR-032).
pub const RADIUS: Pixels = px(crate::theme::CONTROL_RADIUS as f32);

/// Border thickness of chrome: 2 px in the pixel themes, a 1 px hairline otherwise. It is drawn
/// inside the fixed chrome heights, so those do not change.
pub fn border_width(cx: &App) -> Pixels {
    if crate::theme::is_pixel(cx) {
        px(2.)
    } else {
        px(1.)
    }
}

/// Steps the corners of `el` in the pixel themes: four 2 px squares in `backdrop`, the colour of
/// the surface behind `el`, cover its corners. Other themes get `el` unchanged. Only for an element
/// without a border: see [`notch_bordered`].
pub fn notch<E: gpui_kit::Styled + gpui_kit::ParentElement>(el: E, backdrop: Hsla, cx: &App) -> E {
    if !crate::theme::is_pixel(cx) {
        return el;
    }
    el.relative().children(corner_squares(backdrop, true))
}

/// [`notch`] for an element with a border. GPUI paints a border after the element's children, so
/// squares inside it would be covered: they are painted after it instead, as its siblings in
/// `wrapper`. The wrapper takes the element's place in its parent, so give it the sizing the
/// element had there; its box must be the element's border box. Other themes get `el` alone.
pub fn notch_bordered(el: impl IntoElement, wrapper: Div, backdrop: Hsla, cx: &App) -> AnyElement {
    notch_over(el, wrapper, backdrop, true, cx)
}

/// [`notch_bordered`] at the two top corners only, for a box that joins the surface below (the
/// selected editor tab).
pub fn notch_top(el: impl IntoElement, wrapper: Div, backdrop: Hsla, cx: &App) -> AnyElement {
    notch_over(el, wrapper, backdrop, false, cx)
}

fn notch_over(
    el: impl IntoElement,
    wrapper: Div,
    backdrop: Hsla,
    bottom: bool,
    cx: &App,
) -> AnyElement {
    if !crate::theme::is_pixel(cx) {
        return el.into_any_element();
    }
    wrapper
        .relative()
        .child(el)
        .children(corner_squares(backdrop, bottom))
        .into_any_element()
}

/// 2 px squares on the corners of the nearest `relative` box: all four, or the top two.
fn corner_squares(backdrop: Hsla, bottom: bool) -> Vec<Div> {
    let square = || div().absolute().size(px(2.)).bg(backdrop);
    let mut squares = vec![square().top_0().left_0(), square().top_0().right_0()];
    if bottom {
        squares.extend([square().bottom_0().left_0(), square().bottom_0().right_0()]);
    }
    squares
}

/// A toolbar row: fixed height, horizontal padding, items centred and spaced on the grid, a hairline
/// below. Content and order are up to the screen; use [`separator`] between groups.
pub fn toolbar(cx: &App) -> Div {
    h_flex()
        .flex_shrink_0()
        .h(TOOLBAR_HEIGHT)
        .px(space::SM)
        .gap(space::XS)
        .items_center()
        .border_b(border_width(cx))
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

/// The look of a button that closes, removes, stops or discards: the theme's danger colour on a
/// clear background, so it does not read as one of the harmless buttons beside it.
pub fn destructive(cx: &App) -> ButtonVariant {
    let danger = cx.theme().danger;
    ButtonVariant::Custom(
        ButtonCustomVariant::new(cx)
            .foreground(danger)
            .hover(crate::theme::tint(danger, 0.15, cx))
            .active(crate::theme::tint(danger, 0.25, cx)),
    )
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
        .tooltip_with_action(tooltip, action, context_of(action))
}

/// A [`Label`] whose id is the calling line and its text, for helpers that name fields and loops
/// over names.
///
/// `Label::new` takes its id from the calling line alone, so a helper gives all its labels the same
/// id. Screen readers then miss all but the first, and GPUI's debug builds panic while one is
/// connected. Mark such a helper `#[track_caller]` too: two fields with the same name then still
/// differ. Where one line builds equal texts, as in the rows of a list, give each row an id: ids
/// only have to differ within the nearest parent that has one.
#[track_caller]
pub fn named_label(text: impl Into<SharedString>) -> Label {
    let text = text.into();
    let line = ElementId::from(std::panic::Location::caller());
    Label::new(text.clone()).id((line, text))
}

/// A muted caption (secondary text next to a control or under a title), with the id of a
/// [`named_label`].
#[track_caller]
pub fn caption(text: impl Into<SharedString>, cx: &App) -> Label {
    named_label(text)
        .text_size(text::SM)
        .text_color(cx.theme().muted_foreground)
}

/// A small coloured badge (environment tag, counts, states): tinted fill, coloured text.
pub fn badge(text: impl Into<SharedString>, color: Hsla, cx: &App) -> Div {
    badge_on(text, color, cx.theme().background, cx)
}

/// [`badge`] on a surface that is not the window background (the title bar, a tinted or selected
/// row): the pixel corner squares take `backdrop`, so they vanish into that surface.
pub fn badge_on(text: impl Into<SharedString>, color: Hsla, backdrop: Hsla, cx: &App) -> Div {
    let el = div()
        .flex_shrink_0()
        .px(px(6.))
        .py(px(1.))
        .rounded(radius(cx))
        .bg(crate::theme::tint(color, 0.18, cx))
        .text_color(color)
        .text_size(text::XS)
        .child(text.into());
    notch(label_font(el, cx), backdrop, cx)
}

/// The outline of a list or a form inside a dialog or a page. Its rows come from [`rows`].
pub fn panel(cx: &App) -> Div {
    v_flex()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(radius(cx))
        .overflow_hidden()
}

/// The band at the top of a [`panel`]: the names of its columns, or what its rows are.
pub fn panel_head(cx: &App) -> Div {
    h_flex()
        .flex_shrink_0()
        .px(space::MD)
        .py(px(6.))
        .gap(space::SM)
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .text_size(text::SM)
        .text_color(cx.theme().muted_foreground)
}

/// The rows of a [`panel`], with a hairline between them.
pub fn rows(rows: impl IntoIterator<Item = impl IntoElement>, cx: &App) -> Vec<Div> {
    let line = crate::theme::edge(cx.theme().border, 0.6, cx);
    let rows = rows.into_iter().enumerate();
    rows.map(|(i, row)| {
        let row = div().px(space::MD).py(space::SM).child(row);
        row.when(i > 0, |el| el.border_t_1().border_color(line))
    })
    .collect()
}

/// The buttons at the end of a dialog, below a hairline. What is put in first, before a
/// [`spacer`], says something about them.
pub fn dialog_footer(cx: &App) -> Div {
    h_flex()
        .w_full()
        .pt(space::MD)
        .gap(space::SM)
        .border_t_1()
        .border_color(cx.theme().border)
}

/// The icon and colour of what a message says.
pub fn severity_look(severity: Severity, cx: &App) -> (IconName, Hsla) {
    let theme = cx.theme();
    match severity {
        Severity::Info => (IconName::Info, theme.muted_foreground),
        Severity::Success => (IconName::CircleCheck, theme.success),
        Severity::Warning => (IconName::TriangleAlert, theme.warning),
        Severity::Error => (IconName::CircleX, theme.danger),
    }
}

/// A message inside a dialog or a page: what happened, and below it what that means or what to do.
#[track_caller]
pub fn message(
    severity: Severity,
    title: impl Into<SharedString>,
    body: Option<String>,
    cx: &App,
) -> Div {
    let (icon, color) = severity_look(severity, cx);
    let title = named_label(title).font_semibold();
    let body = body.map(|body| named_label(body).text_size(text::MD));
    h_flex()
        .items_start()
        .px(space::MD)
        .py(space::SM)
        .gap(space::SM)
        .rounded(radius(cx))
        .border_1()
        .border_color(crate::theme::edge(color, 0.6, cx))
        .bg(crate::theme::tint(color, 0.10, cx))
        .child(
            div()
                .flex_shrink_0()
                .pt(px(2.))
                .child(Icon::new(icon).size_4().text_color(color)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(title)
                .children(body),
        )
}

/// One choice of a [`segments`] control.
pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Button {
    let button = Button::new(id).small().label(label).selected(selected);
    if !selected {
        return button.ghost();
    }
    let on = crate::theme::tint(cx.theme().primary, 0.28, cx);
    button.with_variant(ButtonVariant::Custom(
        ButtonCustomVariant::new(cx)
            .color(on)
            .foreground(cx.theme().foreground)
            .hover(on)
            .active(on),
    ))
}

/// Choices of which one is always taken, side by side in one frame, so that the taken one stands
/// out from the others.
pub fn segments(choices: impl IntoIterator<Item = impl IntoElement>, cx: &App) -> Div {
    let border = cx.theme().border;
    let choices = choices.into_iter().enumerate();
    h_flex()
        .flex_shrink_0()
        .border_1()
        .border_color(border)
        .rounded(radius(cx))
        .overflow_hidden()
        .children(choices.map(|(i, choice)| {
            let choice = div().child(choice);
            choice.when(i > 0, |el| el.border_l_1().border_color(border))
        }))
}

/// A shortcut as the keys to press: a cap for each, and a wider gap between two steps.
pub fn key_caps(keys: &Keys, cx: &App) -> Div {
    let theme = cx.theme();
    let (border, ground) = (theme.border, theme.secondary);
    let cap = move |key: String| {
        div()
            .px(px(6.))
            .py(px(1.))
            .min_w(px(22.))
            .text_center()
            .border_1()
            .border_color(border)
            .rounded(px(3.))
            .bg(ground)
            .text_size(text::SM)
            .child(key)
    };
    let steps = keys.caps().into_iter();
    h_flex()
        .flex_shrink_0()
        .gap(space::MD)
        .children(steps.map(|step| h_flex().gap(px(3.)).children(step.into_iter().map(cap))))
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

/// A view that is still loading: the loading animation with what is being read, centred in the
/// area.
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
                .child(anim::art("loading-art", Art::Loading, 2))
                .child(caption(label, cx)),
        )
}

/// [`loading`] for a part of a view that sits among other content (a block of figures being read).
pub fn loading_inline(label: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .gap(space::SM)
        .child(anim::art("loading-inline-art", Art::Loading, 1))
        .child(caption(label, cx))
}

/// A centred empty state: the empty-slot animation, headline, one line of guidance, then actions
/// (usually one primary button and keyboard hints).
pub fn empty_state(
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Div {
    empty_state_with_art(
        anim::art("empty-art", Art::Empty, 2),
        title,
        body,
        actions,
        cx,
    )
}

/// A centred failure that replaces a whole view: the error animation (it shakes once, then stays
/// still), what failed, what to do next, then actions.
pub fn error_state(
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Div {
    empty_state_with_art(
        anim::art("error-art", Art::Error, 2),
        title,
        body,
        actions,
        cx,
    )
}

/// [`empty_state`] with any element in place of the animation, for the welcome screen's splash.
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
                .child(heading_font(
                    Label::new(title)
                        .text_size(text::XL)
                        .text_color(cx.theme().foreground),
                    cx,
                ))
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
    let context = context_of(action);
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
        .child(label_font(div().child(label.into()), cx))
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Position, TestAppContext, div, px};

    use super::*;
    use crate::state::AppState;
    use saveslot_store::ThemeChoice;

    /// A window that draws what `build` returns, for reading what was painted.
    struct Probe(Box<dyn Fn(&App) -> AnyElement>);

    impl gpui_kit::Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            h_flex().items_start().p(px(10.)).child((self.0)(cx))
        }
    }

    /// The quads painted for `build`'s element, and the window's scale factor.
    fn painted(
        cx: &mut TestAppContext,
        build: impl Fn(&App) -> AnyElement + 'static,
    ) -> (Vec<gpui_kit::Quad>, f32) {
        let window = cx.add_window(|_, _| Probe(Box::new(build)));
        cx.run_until_parked();
        window
            .update(cx, |_, w, _| (w.painted_quads(), w.scale_factor()))
            .unwrap()
    }

    fn use_theme(name: &str, cx: &mut TestAppContext) {
        cx.update(|cx| {
            let s = &mut cx.global_mut::<AppState>().settings.user.general;
            s.theme = ThemeChoice::Dark;
            s.dark_theme = name.into();
            crate::theme::set_dark(true, cx);
        });
    }

    #[gpui_kit::test]
    fn toolbars_have_a_two_pixel_border_only_in_pixel_themes(cx: &mut TestAppContext) {
        crate::ui_tests::setup(cx);
        for (theme, width) in [(saveslot_store::PIXEL_DARK_THEME, px(2.)), ("Nord", px(1.))] {
            use_theme(theme, cx);
            cx.update(|cx| {
                let mut bar = toolbar(cx);
                assert_eq!(
                    bar.style().border_widths.bottom,
                    Some(width.into()),
                    "{theme}"
                );
            });
        }
    }

    #[gpui_kit::test]
    fn notch_changes_nothing_outside_pixel_themes(cx: &mut TestAppContext) {
        crate::ui_tests::setup(cx);
        let red = gpui_kit::hsla(0., 1., 0.5, 1.);
        for (theme, position) in [
            (saveslot_store::PIXEL_DARK_THEME, Some(Position::Relative)),
            ("Nord", None),
        ] {
            use_theme(theme, cx);
            cx.update(|cx| {
                let mut el = notch(div(), red, cx);
                assert_eq!(el.style().position, position, "{theme}");
            });
        }
    }

    /// GPUI paints a border after the element's children: squares drawn inside a bordered element
    /// are covered by it, so the corners must be painted after the element to show.
    #[gpui_kit::test]
    fn bordered_notch_squares_are_painted_over_the_border(cx: &mut TestAppContext) {
        crate::ui_tests::setup(cx);
        use_theme(saveslot_store::PIXEL_DARK_THEME, cx);
        let red = gpui_kit::hsla(0., 1., 0.5, 1.);
        let blue = gpui_kit::hsla(0.6, 1., 0.5, 1.);
        let (quads, _) = painted(cx, move |cx| {
            let boxed = div().size(px(40.)).border(px(2.)).border_color(blue);
            notch_bordered(boxed, div().flex_none(), red, cx)
        });
        // The scene draws quads in the order of this list (sorted by draw order, then by when
        // they were painted).
        let (at, border) = quads
            .iter()
            .enumerate()
            .find(|(_, q)| q.border_color == blue)
            .expect("the border is painted");
        let b = border.bounds;
        let squares: Vec<_> = quads
            .iter()
            .enumerate()
            .filter(|(_, q)| q.background == red.into())
            .collect();
        assert_eq!(squares.len(), 4, "four corner squares");
        for (i, q) in squares {
            assert!(
                i > at,
                "a corner square is drawn after the border ({i} <= {at})"
            );
            let (o, end) = (q.bounds.origin, q.bounds.bottom_right());
            assert!(
                (o.x == b.origin.x || end.x == b.bottom_right().x)
                    && (o.y == b.origin.y || end.y == b.bottom_right().y),
                "a square sits on a corner of the border: {:?} in {b:?}",
                q.bounds
            );
        }
    }

    #[gpui_kit::test]
    fn the_strip_tab_underline_stays_two_pixels_outside_pixel_themes(cx: &mut TestAppContext) {
        crate::ui_tests::setup(cx);
        use_theme("Nord", cx);
        let primary = cx.update(|cx| cx.theme().primary);
        let (quads, scale) = painted(cx, |cx| {
            div()
                .h(TAB_HEIGHT)
                .child(strip_tab(
                    "t",
                    gpui_kit::assets::IconName::Table,
                    "Data",
                    true,
                    cx,
                ))
                .into_any_element()
        });
        let line = quads
            .iter()
            .find(|q| q.background == primary.into())
            .expect("the selected tab's underline is painted");
        assert_eq!(line.bounds.size.height.as_f32(), 2. * scale);
    }

    #[gpui_kit::test]
    fn badge_text_is_pixel_only_in_pixel_themes(cx: &mut TestAppContext) {
        crate::ui_tests::setup(cx);
        for (theme, family) in [
            (saveslot_store::PIXEL_DARK_THEME, Some(PIXEL_FONT)),
            ("Nord", None),
        ] {
            use_theme(theme, cx);
            cx.update(|cx| {
                let mut b = badge("TAG", gpui_kit::hsla(0., 1., 0.5, 1.), cx);
                let got = b
                    .style()
                    .text_style()
                    .font_family
                    .as_ref()
                    .map(|f| f.to_string());
                assert_eq!(got.as_deref(), family, "{theme}");
            });
        }
    }
}
