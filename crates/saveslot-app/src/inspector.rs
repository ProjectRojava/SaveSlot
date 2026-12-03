//! Cell inspector: full value in a read-only editor with Text / JSON / Hex views.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div, px,
};
use saveslot_core::{TypeClass, format_bytes, hex_dump, json_pretty};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectView {
    Text,
    Json,
    Hex,
}

impl InspectView {
    fn label(self) -> &'static str {
        match self {
            InspectView::Text => "Text",
            InspectView::Json => "JSON",
            InspectView::Hex => "Hex",
        }
    }
}

pub struct Inspector {
    column: String,
    type_name: String,
    value: Option<String>,
    pub view: InspectView,
    views: Vec<InspectView>,
    text: Entity<EditorState>,
    json: Option<Entity<EditorState>>,
    hex: Option<Entity<EditorState>>,
}

impl Inspector {
    pub fn new(
        column: String,
        type_name: String,
        class: TypeClass,
        value: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shown = value.clone().unwrap_or_default();
        let make = |text: &str,
                    lang: Option<&'static str>,
                    window: &mut Window,
                    cx: &mut Context<Self>| {
            let text = text.to_owned();
            cx.new(|cx| {
                let mut s = EditorState::new(window, cx);
                if let Some(l) = lang {
                    s = s.language(l);
                }
                s.set_value(text, window, cx);
                s
            })
        };
        let text = make(&shown, None, window, cx);
        let mut views = vec![InspectView::Text];
        // JSON view only when the value parses (json/jsonb columns, or text that happens to be JSON).
        let json = value
            .as_deref()
            .filter(|_| matches!(class, TypeClass::Json | TypeClass::Text | TypeClass::Other))
            .and_then(json_pretty)
            .map(|pretty| make(&pretty, Some("json"), window, cx));
        if json.is_some() {
            views.push(InspectView::Json);
        }
        let hex = (class == TypeClass::Bytea)
            .then(|| value.as_deref().map(hex_dump))
            .flatten()
            .map(|d| make(&d, None, window, cx));
        if hex.is_some() {
            views.push(InspectView::Hex);
        }
        let view = if json.is_some() && class == TypeClass::Json {
            InspectView::Json
        } else {
            views[0]
        };
        Self {
            column,
            type_name,
            value,
            view,
            views,
            text,
            json,
            hex,
        }
    }

    #[cfg(test)]
    pub fn available_views(&self) -> &[InspectView] {
        &self.views
    }

    fn lengths(&self) -> String {
        match &self.value {
            None => "NULL".to_owned(),
            Some(v) => format!("{} chars · {}", v.chars().count(), format_bytes(v.len())),
        }
    }
}

impl Render for Inspector {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let tabs = self.views.iter().map(|v| {
            let v = *v;
            let b = Button::new(v.label()).small().label(v.label());
            let b = if v == self.view {
                b.primary()
            } else {
                b.ghost()
            };
            b.on_click(cx.listener(move |this, _, _, cx| {
                this.view = v;
                cx.notify();
            }))
        });
        let editor = match self.view {
            InspectView::Text => &self.text,
            InspectView::Json => self.json.as_ref().unwrap_or(&self.text),
            InspectView::Hex => self.hex.as_ref().unwrap_or(&self.text),
        };
        v_flex()
            .gap_2()
            .w_full()
            .child(
                h_flex()
                    .gap_2()
                    .child(Label::new(self.column.clone()))
                    .child(Label::new(self.type_name.clone()).text_color(muted))
                    .child(div().flex_1())
                    .child(
                        Label::new(self.lengths())
                            .text_color(muted)
                            .text_size(px(12.)),
                    ),
            )
            .child(
                h_flex().gap_1().children(tabs).child(div().flex_1()).child(
                    Button::new("copy-value")
                        .small()
                        .label("Copy value")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(v) = &this.value {
                                cx.write_to_clipboard(ClipboardItem::new_string(v.clone()));
                            }
                        })),
                ),
            )
            .child(Editor::new(editor).readonly(true).h(px(320.)))
    }
}
