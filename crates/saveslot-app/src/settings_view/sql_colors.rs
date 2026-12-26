//! The "SQL colours" row: the user's own colours per kind of theme, on a preview of the theme they
//! are for (ADR-103). Like the rest of the dialog it edits the draft.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::InputEvent;
use gpui_kit::component::theme::ThemeConfig;
use gpui_kit::{Focusable as _, HighlightStyle, StyledText, UnderlineStyle, rgb};
use saveslot_store::{PartColors, Rgb, SqlPart};

use super::*;

/// Contrast a text needs with its background, and a line (WCAG 1.4.3 and 1.4.11).
const VISIBLE: f64 = 3.0;

/// One of every part. `Error` is the line under a misspelt column.
const SCRIPT: &[&[(Option<SqlPart>, &str)]] = {
    use SqlPart::*;
    &[
        &[(Some(Comment), "-- Active customers this year")],
        &[
            (Some(Keyword), "SELECT"),
            (None, " "),
            (Some(Alias), "c"),
            (None, "."),
            (Some(Column), "name"),
            (None, ", "),
            (Some(Function), "count"),
            (None, "(*) "),
            (Some(Keyword), "AS"),
            (None, " "),
            (Some(Alias), "orders"),
        ],
        &[
            (Some(Keyword), "FROM"),
            (None, " "),
            (Some(Table), "customers"),
            (None, " "),
            (Some(Alias), "c"),
        ],
        &[
            (Some(Keyword), "JOIN"),
            (None, " "),
            (Some(Table), "orders"),
            (None, " "),
            (Some(Alias), "o"),
            (None, " "),
            (Some(Keyword), "ON"),
            (None, " "),
            (Some(Alias), "o"),
            (None, "."),
            (Some(Column), "customer_id"),
            (None, " = "),
            (Some(Alias), "c"),
            (None, "."),
            (Some(Column), "id"),
        ],
        &[
            (Some(Keyword), "WHERE"),
            (None, " "),
            (Some(Alias), "c"),
            (None, "."),
            (Some(Column), "status"),
            (None, " = "),
            (Some(String), "'active'"),
        ],
        &[
            (None, "  "),
            (Some(Keyword), "AND"),
            (None, " "),
            (Some(Alias), "o"),
            (None, "."),
            (Some(Column), "total"),
            (None, " > "),
            (Some(Number), "100"),
        ],
        &[
            (None, "  "),
            (Some(Keyword), "AND"),
            (None, " "),
            (Some(Alias), "o"),
            (None, "."),
            (Some(Column), "placed_at"),
            (None, " >= "),
            (Some(Parameter), ":since"),
        ],
        &[
            (None, "  "),
            (Some(Keyword), "AND"),
            (None, " "),
            (Some(Alias), "c"),
            (None, "."),
            (Some(Error), "regoin"),
            (None, " = "),
            (Some(String), "'EU'"),
        ],
    ]
};

pub(super) fn part_label(part: SqlPart) -> std::string::String {
    t!(match part {
        SqlPart::Keyword => "sql-colors-keyword",
        SqlPart::Table => "sql-colors-table",
        SqlPart::Column => "sql-colors-column",
        SqlPart::Alias => "sql-colors-alias",
        SqlPart::Function => "sql-colors-function",
        SqlPart::String => "sql-colors-string",
        SqlPart::Number => "sql-colors-number",
        SqlPart::Comment => "sql-colors-comment",
        SqlPart::Parameter => "sql-colors-parameter",
        SqlPart::Error => "sql-colors-error",
    })
}

struct PartRow {
    part: SqlPart,
    text: Entity<InputState>,
    picker: Entity<ColorPickerState>,
}

pub(super) struct SqlColors {
    /// Whether the colours for dark themes are shown.
    dark: bool,
    rows: Vec<PartRow>,
    look: Option<Look>,
    /// The part whose swatch has the keyboard focus, which the library does not show.
    focused: Option<SqlPart>,
}

/// How the draft's theme looks with the draft's colours, and what that was worked out from.
struct Look {
    theme: Rc<ThemeConfig>,
    own: PartColors,
    background: Hsla,
    /// What the box of an error message is laid on.
    around: Hsla,
    foreground: Hsla,
    styles: [HighlightStyle; SqlPart::ALL.len()],
    colors: [Rgb; SqlPart::ALL.len()],
}

fn hsla(Rgb([r, g, b]): Rgb) -> Hsla {
    rgb(u32::from_be_bytes([0, r, g, b])).into()
}

/// The colour itself, whatever transparency the picker was left at.
fn opaque(color: Hsla) -> Rgb {
    let color = Hsla { a: 1.0, ..color };
    theme::over(color, color)
}

impl SqlColors {
    pub(super) fn new(
        window: &mut Window,
        subs: &mut Vec<gpui_kit::Subscription>,
        cx: &mut Context<SettingsView>,
    ) -> Self {
        let rows = SqlPart::ALL
            .into_iter()
            .map(|part| {
                let text = cx.new(|cx| InputState::new(window, cx));
                let picker = cx.new(|cx| ColorPickerState::new(window, cx));
                subs.push(cx.subscribe_in(
                    &text,
                    window,
                    move |this, text, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::Change) {
                            if let Ok(color) = text.read(cx).value().trim().parse() {
                                this.set_color(part, color, window, cx);
                            }
                            cx.notify();
                        }
                    },
                ));
                subs.push(cx.subscribe_in(
                    &picker,
                    window,
                    move |this, picker, event: &ColorPickerEvent, window, cx| {
                        let ColorPickerEvent::Change(Some(color)) = event else {
                            return;
                        };
                        if color.a < 1.0 {
                            let solid = Hsla { a: 1.0, ..*color };
                            picker.update(cx, |p, cx| p.set_value(solid, window, cx));
                        }
                        this.set_color(part, opaque(*color), window, cx);
                        this.sync_colors(&[part], window, cx);
                    },
                ));
                PartRow { part, text, picker }
            })
            .collect();
        Self {
            dark: theme::is_dark(cx),
            rows,
            look: None,
            focused: None,
        }
    }

    pub(super) fn find_focus(&mut self, window: &Window, cx: &gpui_kit::App) {
        let row = self
            .rows
            .iter()
            .find(|r| r.picker.focus_handle(cx).is_focused(window));
        self.focused = row.map(|r| r.part);
    }
}

impl SettingsView {
    fn look(&mut self, cx: &gpui_kit::App) -> &Look {
        let dark = self.sql_colors.dark;
        let general = &self.draft.general;
        let name = if dark {
            &general.dark_theme
        } else {
            &general.light_theme
        };
        let theme = cx.global::<theme::ThemeCatalog>().resolve(name, dark);
        let own = self.draft.editor.colors.of(dark);
        let known = self.sql_colors.look.take();
        let look = known
            .filter(|l| Rc::ptr_eq(&l.theme, &theme) && l.own == *own)
            .unwrap_or_else(|| {
                let config = theme::theme_for(name, dark, &self.draft.editor.colors, cx);
                let applied = theme::applied(&config);
                Look {
                    theme,
                    own: own.clone(),
                    background: theme::editor_background(&applied),
                    around: applied.background,
                    foreground: applied.foreground,
                    styles: SqlPart::ALL.map(|p| theme::part_style(&applied, p)),
                    colors: SqlPart::ALL.map(|p| theme::part_color(&applied, p)),
                }
            });
        self.sql_colors.look.insert(look)
    }

    fn own_colors(&mut self) -> &mut PartColors {
        self.draft.editor.colors.of_mut(self.sql_colors.dark)
    }

    /// Makes `color` the user's own for the part, unless the part has it already.
    fn set_color(
        &mut self,
        part: SqlPart,
        color: Rgb,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.look(cx).colors.get(part as usize) != Some(&color) {
            self.own_colors().insert(part, color);
            self.sync_colors(&[], window, cx);
        }
    }

    /// Puts the fields and swatches in step with the draft. What is not a colour yet is still being
    /// typed, and stays unless its part is one of `also`.
    pub(super) fn sync_colors(
        &mut self,
        also: &[SqlPart],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let colors = self.look(cx).colors;
        for (row, color) in self.sql_colors.rows.iter().zip(colors) {
            let there = row.text.read(cx).value().trim().parse::<Rgb>();
            if there != Ok(color) && (there.is_ok() || also.contains(&row.part)) {
                row.text
                    .update(cx, |s, cx| s.set_value(color.to_string(), window, cx));
            }
            if row.picker.read(cx).value().map(opaque) != Some(color) {
                row.picker
                    .update(cx, |p, cx| p.set_value(hsla(color), window, cx));
            }
        }
        cx.notify();
    }

    fn reset_color(&mut self, part: SqlPart, window: &mut Window, cx: &mut Context<Self>) {
        self.own_colors().remove(&part);
        self.sync_colors(&[part], window, cx);
        // The button goes away, and the focus with it.
        if let Some(row) = self.sql_colors.rows.iter().find(|r| r.part == part) {
            row.text.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    pub(super) fn render_sql_colors(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let look = self.look(cx);
        let preview = preview(look);
        let own = look.own.clone();
        let background = opaque(look.background);
        // The library writes the message in the colour of the line, on a tint of it.
        let messages_too = own.get(&SqlPart::Error).is_none_or(|color| {
            let ground = theme::over(hsla(*color).opacity(0.2), look.around);
            theme::contrast(*color, ground) >= theme::READABLE
        });
        let hard_to_read: Vec<_> = own
            .iter()
            .filter(|(part, color)| {
                let enough = if **part == SqlPart::Error {
                    VISIBLE
                } else {
                    theme::READABLE
                };
                theme::contrast(**color, background) < enough
            })
            .map(|(part, _)| part_label(*part))
            .collect();
        let notes = [
            (!hard_to_read.is_empty())
                .then(|| t!("sql-colors-hard-to-read", parts = hard_to_read.join(", "))),
            (!messages_too).then(|| t!("sql-colors-messages-hard-to-read")),
        ];

        let modes = segmented(
            "sql-colors-mode",
            vec![
                (t!("sql-colors-dark").into(), Some(IconName::Moon)),
                (t!("sql-colors-light").into(), Some(IconName::Sun)),
            ],
            usize::from(!self.sql_colors.dark),
            cx,
            |v, i, window, cx| {
                v.sql_colors.dark = i == 0;
                v.sync_colors(&SqlPart::ALL, window, cx);
            },
        );
        let reset_all = Button::new("sql-colors-reset-all")
            .small()
            .ghost()
            .icon(IconName::Undo2)
            .label(t!("sql-colors-reset-all"))
            .disabled(own.is_empty())
            .on_click(cx.listener(|this, _, window, cx| {
                this.own_colors().clear();
                this.sync_colors(&SqlPart::ALL, window, cx);
            }));
        let (border, mono, size) = {
            let t = cx.theme();
            (t.border, t.mono_font_family.clone(), t.mono_font_size)
        };
        let rows: Vec<_> = self
            .sql_colors
            .rows
            .iter()
            .map(|row| {
                let focused = self.sql_colors.focused == Some(row.part);
                render_part(row, own.contains_key(&row.part), focused, cx)
            })
            .collect();
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(ui::caption(t!("sql-colors-for"), cx))
                    .child(modes)
                    .child(div().flex_1())
                    .child(reset_all),
            )
            .child(
                h_flex()
                    .gap_6()
                    .items_start()
                    .child(v_flex().w(px(310.)).flex_shrink_0().gap_1().children(rows))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(
                                preview
                                    .border_1()
                                    .border_color(border)
                                    .font_family(mono)
                                    .text_size(size),
                            )
                            .children(notes.into_iter().flatten().map(|note| {
                                h_flex()
                                    .gap_1p5()
                                    .items_start()
                                    .child(
                                        Icon::new(IconName::TriangleAlert)
                                            .size_4()
                                            .flex_none()
                                            .text_color(cx.theme().warning),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(ui::named_label(note).text_xs()),
                                    )
                            })),
                    ),
            )
            .into_any_element()
    }
}

fn render_part(row: &PartRow, own: bool, focused: bool, cx: &mut Context<SettingsView>) -> Div {
    let (part, ix) = (row.part, row.part as usize);
    let name = part_label(part);
    let wrong = row.text.read(cx).value().trim().parse::<Rgb>().is_err();
    v_flex()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .p(px(1.))
                        .rounded(px(6.))
                        .border_2()
                        .border_color(if focused {
                            cx.theme().ring
                        } else {
                            cx.theme().transparent
                        })
                        .child(
                            ColorPicker::new(&row.picker)
                                .small()
                                .accessibility_label(t!("sql-colors-pick", part = name.clone())),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(ui::named_label(name.clone()).text_sm()),
                )
                .child(
                    div().w(px(100.)).flex_shrink_0().child(
                        Input::new(&row.text)
                            .id(("sql-color", ix))
                            .aria_label(t!("sql-colors-of", part = name.clone()))
                            .small(),
                    ),
                )
                .child(div().w(px(RESET_SLOT)).flex_shrink_0().when(own, |d| {
                    let label = t!("sql-colors-reset", part = name);
                    d.child(
                        Button::new(("sql-color-reset", ix))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Undo2)
                            .accessibility_label(label.clone())
                            .tooltip(label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.reset_color(part, window, cx);
                            })),
                    )
                })),
        )
        .when(wrong, |d| {
            d.child(
                gpui_kit::component::label::Label::new(t!("sql-colors-wrong"))
                    .id(("sql-color-wrong", ix))
                    .text_xs()
                    .text_color(cx.theme().danger),
            )
        })
}

/// The script as the editor would show it.
fn preview(look: &Look) -> Div {
    let style = |part: SqlPart| look.styles.get(part as usize).copied().unwrap_or_default();
    v_flex()
        .p_3()
        .rounded_md()
        .overflow_hidden()
        .whitespace_nowrap()
        .bg(look.background)
        .text_color(look.foreground)
        .children(SCRIPT.iter().map(|line| {
            let mut text = std::string::String::new();
            let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
            for (part, piece) in *line {
                let start = text.len();
                text.push_str(piece);
                let Some(part) = *part else { continue };
                let style = if part == SqlPart::Error {
                    HighlightStyle {
                        underline: Some(UnderlineStyle {
                            thickness: px(1.),
                            color: style(part).color,
                            wavy: true,
                        }),
                        ..style(SqlPart::Column)
                    }
                } else {
                    style(part)
                };
                highlights.push((start..text.len(), style));
            }
            div().child(StyledText::new(text).with_highlights(highlights))
        }))
}

#[cfg(test)]
impl SettingsView {
    pub fn color_text_for_test(&self, part: SqlPart, cx: &gpui_kit::App) -> std::string::String {
        let row = &self.sql_colors.rows[part as usize];
        row.text.read(cx).value().to_string()
    }

    pub fn focused_swatch_for_test(&self) -> Option<SqlPart> {
        self.sql_colors.focused
    }

    pub fn color_picker_for_test(&self, part: SqlPart) -> Entity<ColorPickerState> {
        self.sql_colors.rows[part as usize].picker.clone()
    }

    pub fn color_preview_for_test(&mut self, cx: &gpui_kit::App) -> (Rgb, Vec<Rgb>) {
        let look = self.look(cx);
        (opaque(look.background), look.colors.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview_has_every_part() {
        for part in SqlPart::ALL {
            let there = SCRIPT
                .iter()
                .any(|l| l.iter().any(|(p, _)| *p == Some(part)));
            assert!(there, "{part:?}");
        }
    }

    #[test]
    fn a_colour_survives_the_picker() {
        for n in (0..=0xff_ffff).step_by(997) {
            let [_, r, g, b] = u32::to_be_bytes(n);
            let color = Rgb([r, g, b]);
            assert_eq!(opaque(hsla(color)), color);
        }
    }
}
