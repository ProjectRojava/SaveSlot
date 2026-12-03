//! Application-wide actions (design §11.2).

use gpui_kit::actions;

actions!(
    saveslot,
    [
        Quit,
        NewConnection,
        ToggleTheme,
        ShowTestNotification,
        RunAsyncDemo,
        OpenWorkspace,
        BackToConnections,
        ForcePanic
    ]
);
