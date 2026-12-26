//! Listens for a shortcut: while a [`Recorder`] lives, every key press goes to it and to nothing
//! else, menus included. (On macOS the window sees a key before the menu bar does.)

use std::time::Duration;

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, Keystroke, Subscription, Task,
};
use saveslot_core::keymap::{Keys, Os};

/// How long after a press the shortcut is taken as complete.
pub(crate) const PAUSE: Duration = Duration::from_secs(1);

const SHIFT: &str = "shift";

/// The pressed shortcut, sent once.
pub(crate) struct Recorded(pub Keys);

pub(crate) struct Recorder {
    presses: Vec<String>,
    /// The last press has not ended, so the same key again is the keyboard repeating it.
    held: bool,
    listening: Option<Subscription>,
    timer: Option<Task<()>>,
}

impl EventEmitter<Recorded> for Recorder {}

impl Recorder {
    /// Listens from now on, until the shortcut is complete or the recorder is dropped.
    pub fn start(cx: &mut App) -> Entity<Self> {
        cx.new(|cx: &mut Context<Self>| {
            let me = cx.weak_entity();
            let listening = cx.intercept_keystrokes(move |ev, _, cx| {
                cx.stop_propagation();
                me.update(cx, |r, cx| r.press(&ev.keystroke, cx)).ok();
            });
            Self {
                presses: Vec::new(),
                held: false,
                listening: Some(listening),
                timer: None,
            }
        })
    }

    /// What was pressed so far, as people read it.
    pub fn so_far(&self) -> Option<String> {
        Keys::parse(&self.presses.join(" "), Os::current())
            .ok()
            .map(|k| k.to_string())
    }

    /// A key or modifier went up. macOS does not report a key that goes up while Cmd is down, but
    /// it does report Cmd.
    pub fn released(&mut self) {
        self.held = false;
    }

    fn press(&mut self, stroke: &Keystroke, cx: &mut Context<Self>) {
        if self.listening.is_none() {
            return;
        }
        let text = stroke.unparse(cx.platform_info().os);
        if text == SHIFT {
            // Shift counts only as Shift twice.
            if self.presses.iter().all(|p| p == SHIFT) {
                self.presses.push(text);
            }
        } else if Keys::parse(&text, Os::current()).is_ok() {
            if self.held && self.presses.last() == Some(&text) {
                return;
            }
            self.held = true;
            self.presses.retain(|p| p != SHIFT);
            self.presses.push(text);
        } else {
            // Another modifier alone, or a key that no shortcut can have.
            return;
        }
        if self.presses.len() == 2 {
            self.finish(cx);
            return;
        }
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |r, cx| r.finish(cx)).ok();
        }));
        cx.notify();
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        match Keys::parse(&self.presses.join(" "), Os::current()) {
            Ok(keys) => {
                self.listening = None;
                cx.emit(Recorded(keys));
            }
            // Shift once.
            Err(_) => self.presses.clear(),
        }
        cx.notify();
    }
}
