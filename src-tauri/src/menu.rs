//! The application menu. The important part is "Close Tab": the usual Cmd+W
//! would close the only window and with it every session. Outside macOS the
//! shortcut is Ctrl+Shift+W, because Ctrl+W belongs to the shell running in
//! the terminal.

use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Runtime};

const CLOSE_TAB: &str = "close-tab";

pub fn install<R: Runtime>(
    app: &AppHandle<R>,
    on_close_tab: impl Fn() + Send + Sync + 'static,
) -> tauri::Result<()> {
    let mac = cfg!(target_os = "macos");
    let close_tab = MenuItemBuilder::with_id(CLOSE_TAB, "Close Tab")
        .accelerator(if mac { "Cmd+W" } else { "Ctrl+Shift+W" })
        .build(app)?;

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
    let mut window = SubmenuBuilder::new(app, "Window")
        .item(&close_tab)
        .minimize();
    if !mac {
        window = window.separator().quit();
    }
    let window = window.build()?;

    let mut menu = MenuBuilder::new(app);
    if mac {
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
        menu = menu.item(&application);
    }
    app.set_menu(menu.items(&[&edit, &view, &window]).build()?)?;

    app.on_menu_event(move |_app, event| {
        if event.id() == CLOSE_TAB {
            on_close_tab();
        }
    });
    Ok(())
}
