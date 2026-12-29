//! The time between the two steps of a shortcut. GPUI hands a second key that ends no shortcut to
//! what has the focus, so Ctrl+K Ctrl+X would cut, and it waits for that key without a limit.

use std::time::Duration;

use gpui_kit::{Context, KeyContext, Keystroke, Subscription, Task, Window};

/// How long the second step may take.
pub const WAIT: Duration = Duration::from_secs(5);

/// The first step of a shortcut, while its second is awaited. One that types a character, or that
/// is also a shortcut of its own, is left to GPUI: that waits a second, and then the key counts.
fn first_step(window: &Window, context: &[KeyContext], cx: &gpui_kit::App) -> Option<Keystroke> {
    let [first] = window.pending_input_keystrokes()? else {
        return None;
    };
    let m = first.modifiers;
    let held = m.control || m.alt || m.platform || m.function;
    let keymap = cx.key_bindings();
    let (alone, _) = keymap
        .borrow()
        .bindings_for_input(std::slice::from_ref(first), context);
    (held && alone.is_empty()).then(|| first.clone())
}

/// Ends the wait. GPUI does that when the focus moves; it comes back before anyone is told.
fn end(window: &mut Window, cx: &mut gpui_kit::App) {
    let focused = window.focused(cx);
    window.blur(cx);
    if let Some(focused) = focused {
        window.focus(&focused, cx);
    }
}

/// Watches the window: a second key that ends no shortcut does nothing, and the wait has an end.
pub fn watch<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> [Subscription; 2] {
    let here = window.window_handle();
    let second = cx.intercept_keystrokes(move |ev, window, cx| {
        if window.window_handle() != here {
            return;
        }
        let Some(first) = first_step(window, &ev.context_stack, cx) else {
            return;
        };
        let both = [first, ev.keystroke.clone()];
        let (done, more) = cx
            .key_bindings()
            .borrow()
            .bindings_for_input(&both, &ev.context_stack);
        if !done.is_empty() || more {
            return;
        }
        cx.stop_propagation();
        // The first key repeats while it is held down, and a modifier alone may begin the second.
        let [first, second] = both;
        if second != first && !second.is_modifier_key() {
            end(window, cx);
        }
    });
    let mut limit: Option<Task<()>> = None;
    let wait = cx.observe_pending_input(window, move |_, window, cx| {
        let waits = first_step(window, &window.context_stack(), cx).is_some();
        let next = waits.then(|| {
            cx.spawn_in(window, async move |_, cx| {
                cx.background_executor().timer(WAIT).await;
                cx.update(end).ok();
            })
        });
        // The time of an earlier wait no longer counts.
        drop(std::mem::replace(&mut limit, next));
    });
    [second, wait]
}
