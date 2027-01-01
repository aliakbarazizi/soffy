//! The application menu of macOS. The important part is "Close Tab": the
//! usual Cmd+W would close the only window and with it every session.
//!
//! Windows and Linux have no menu: there it would be a bar inside the window,
//! above the tabs. The page takes their Close Tab shortcut itself.

use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Runtime};

const CLOSE_TAB: &str = "close-tab";

pub fn install<R: Runtime>(
    app: &AppHandle<R>,
    on_close_tab: impl Fn() + Send + Sync + 'static,
) -> tauri::Result<()> {
    let close_tab = MenuItemBuilder::with_id(CLOSE_TAB, "Close Tab")
        .accelerator("Cmd+W")
        .build(app)?;

    let name = app.package_info().name.clone();
    let application = SubmenuBuilder::new(app, name)
        .about(None)
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .quit()
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let view = SubmenuBuilder::new(app, "View").fullscreen().build()?;
    let window = SubmenuBuilder::new(app, "Window")
        .item(&close_tab)
        .minimize()
        .build()?;
    app.set_menu(
        MenuBuilder::new(app)
            .items(&[&application, &edit, &view, &window])
            .build()?,
    )?;

    app.on_menu_event(move |_app, event| {
        if event.id() == CLOSE_TAB {
            on_close_tab();
        }
    });
    Ok(())
}
