//! The *Data source…* dialog: which data source, database and schema a workspace file or folder
//! is for (ADR-085). An empty field is taken from the folder above; all empty removes the entry.

use std::path::PathBuf;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{IndexPath, WindowExt as _, v_flex};
use gpui_kit::{
    App, AppContext as _, Entity, IntoElement as _, ParentElement as _, Styled as _, Window,
};
use saveslot_core::workspace::Mapping;
use uuid::Uuid;

use crate::i18n::t;
use crate::notify::{Notice, Severity, notify};
use crate::ui;
use crate::workspace_state;

#[derive(Clone)]
pub struct MappingForm {
    pub source: Entity<SelectState<Vec<String>>>,
    pub database: Entity<InputState>,
    pub schema: Entity<InputState>,
    /// The data source behind each row of `source`; the first row is "as the folder above".
    ids: Vec<Option<Uuid>>,
}

impl MappingForm {
    fn mapping(&self, cx: &App) -> Mapping {
        let text = |input: &Entity<InputState>| {
            let value = input.read(cx).value().trim().to_string();
            (!value.is_empty()).then_some(value)
        };
        let row = self
            .source
            .read(cx)
            .selected_index(cx)
            .map_or(0, |ix| ix.row);
        Mapping {
            source: self.ids.get(row).copied().flatten(),
            database: text(&self.database),
            schema: text(&self.schema),
        }
    }
}

/// Open the dialog for `path`. `None` when it is not inside the open workspace.
pub fn open(path: PathBuf, window: &mut Window, cx: &mut App) -> Option<MappingForm> {
    let workspace = workspace_state::current(cx)?;
    let (own, choices) = {
        let w = workspace.read(cx);
        if !w.holds(&path) {
            return None;
        }
        (w.own_mapping(&path), w.choices())
    };
    let mut ids = vec![None];
    let mut names = vec![t!("mapping-inherit")];
    for (id, name) in choices {
        ids.push(Some(id));
        names.push(name);
    }
    if let Some(id) = own.source
        && !ids.contains(&Some(id))
    {
        ids.push(Some(id));
        names.push(t!("mapping-unknown-source"));
    }
    let row = ids.iter().position(|i| *i == own.source).unwrap_or(0);
    let form = MappingForm {
        source: cx.new(|cx| SelectState::new(names, Some(IndexPath::new(row)), window, cx)),
        database: cx
            .new(|cx| InputState::new(window, cx).default_value(own.database.unwrap_or_default())),
        schema: cx
            .new(|cx| InputState::new(window, cx).default_value(own.schema.unwrap_or_default())),
        ids,
    };
    let title = t!(
        "mapping-title",
        name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    );
    let shown = form.clone();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (form, path) = (shown.clone(), path.clone());
        let field = |label: String, control: gpui_kit::AnyElement| {
            v_flex().gap(ui::space::XS).child(label).child(control)
        };
        alert
            .title(title.clone())
            .description(
                v_flex()
                    .gap(ui::space::MD)
                    .child(field(
                        t!("mapping-source"),
                        Select::new(&form.source).into_any_element(),
                    ))
                    .child(field(
                        t!("mapping-database"),
                        Input::new(&form.database).into_any_element(),
                    ))
                    .child(field(
                        t!("mapping-schema"),
                        Input::new(&form.schema).into_any_element(),
                    )),
            )
            .ok_text(t!("mapping-save"))
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                let mapping = form.mapping(cx);
                let Some(workspace) = workspace_state::current(cx) else {
                    return true;
                };
                let saved = workspace.update(cx, |w, cx| {
                    cx.notify();
                    w.set_mapping(&path, Some(mapping))
                });
                match saved {
                    Ok(()) => true,
                    Err(why) => {
                        notify(
                            window,
                            cx,
                            Notice::new(Severity::Warning, t!("mapping-not-saved"), why),
                        );
                        false
                    }
                }
            })
    });
    Some(form)
}
