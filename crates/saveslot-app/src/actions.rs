//! Application-wide actions (design §11.2).

use gpui_kit::actions;

actions!(
    saveslot,
    [
        Quit,
        NewConnection,
        EditConnection,
        DuplicateConnection,
        DeleteConnection,
        TestConnection,
        Connect,
        CancelConnect,
        Disconnect,
        Reconnect,
        BackToConnections,
        ToggleTheme,
        ShowTestNotification,
        RunAsyncDemo,
        ForcePanic,
        FocusSidebarFilter,
        Refresh,
        OpenData,
        OpenStructure,
        CopyName,
        CopyQualifiedName,
        SelectStarQuery,
        CloseTab,
        MoveTabLeft,
        MoveTabRight,
        SidebarUp,
        SidebarDown,
        SidebarLeft,
        SidebarRight,
        SidebarActivate,
    ]
);
