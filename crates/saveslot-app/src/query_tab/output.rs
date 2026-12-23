//! Result tabs (pin, rename, close) and the Output timeline's click-to-source (Phase 11l).

use super::*;

impl QueryTab {
    fn after_results_changed(&mut self, cx: &mut Context<Self>) {
        self.selected_cell = None;
        self.renaming = None;
        self.active = match self.active {
            Some(i) if i < self.results.len() => Some(i),
            _ if self.results.is_empty() => None,
            _ => Some(self.results.len() - 1),
        };
        cx.notify();
    }

    /// Keep (or release) a result: the next run opens its results beside a pinned one.
    pub fn toggle_pin(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(r) = self.results.get_mut(ix) {
            r.pinned = !r.pinned;
            cx.notify();
        }
    }

    /// Close a result. A pinned one asks first.
    pub fn close_result(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.results.get(ix) else {
            return;
        };
        if !r.pinned {
            self.remove_result(ix, cx);
            return;
        }
        let me = cx.entity();
        let title = r.title.to_string();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let me = me.clone();
            alert
                .title(format!("Close pinned result \"{title}\"?"))
                .description("It was pinned to keep it. This cannot be undone.")
                .ok_text("Close")
                .ok_variant(gpui_kit::component::button::ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    me.update(cx, |t, cx| t.remove_result(ix, cx));
                    true
                })
        });
    }

    fn remove_result(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.results.len() {
            self.results.remove(ix);
            self.after_results_changed(cx);
        }
    }

    /// Close every result but this one and the pinned ones.
    pub fn close_other_results(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.results.len() {
            return;
        }
        let keep: Vec<bool> = self
            .results
            .iter()
            .enumerate()
            .map(|(i, r)| i == ix || r.pinned)
            .collect();
        let mut flags = keep.iter();
        self.results
            .retain(|_| flags.next().copied().unwrap_or(true));
        self.active = Some(keep[..ix].iter().filter(|k| **k).count());
        self.after_results_changed(cx);
    }

    /// Start renaming a result: an input replaces the tab strip's buttons until Enter or Escape.
    pub fn start_rename(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.results.get(ix) else {
            return;
        };
        let title = r.title.to_string();
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_value(title, window, cx);
            s
        });
        self._subs.push(cx.subscribe_in(
            &input,
            window,
            move |this, input, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    let name = input.read(cx).value().trim().to_owned();
                    this.rename_result(ix, &name, cx);
                }
                InputEvent::Blur => {
                    this.renaming = None;
                    cx.notify();
                }
                _ => {}
            },
        ));
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.renaming = Some((ix, input));
        cx.notify();
    }

    pub fn rename_result(&mut self, ix: usize, title: &str, cx: &mut Context<Self>) {
        if let Some(r) = self.results.get_mut(ix)
            && !title.is_empty()
        {
            r.title = title.to_owned().into();
        }
        self.renaming = None;
        cx.notify();
    }

    /// Empty the Output timeline.
    pub fn clear_output(&mut self, cx: &mut Context<Self>) {
        self.messages.clear();
        cx.notify();
    }

    /// Move to the statement an Output entry is about; for an error, to the failing position.
    pub fn jump_to_source(&mut self, source: &Source, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(error) = &source.error
            && error.position.is_some()
        {
            self.go_to_error(error, source.stmt_start, window, cx);
            return;
        }
        let at = source.stmt_start.min(self.text(cx).len());
        self.editor.update(cx, |e, cx| {
            let pos = e.text().offset_to_position(at);
            e.set_cursor_position(pos, window, cx);
        });
    }
}
