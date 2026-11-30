use gpui::{
    App, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use shellbay::ui::ShellbayApp;

fn main() {
    Application::new().run(move |cx: &mut App| {
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(1240.0), px(780.0)), cx);
        let window_handle = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Shellbay".into()),
                        appears_transparent: false,
                        traffic_light_position: None,
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    let app = cx.new(ShellbayApp::new);
                    let app_for_close = app.downgrade();
                    window.on_window_should_close(cx, move |_window, cx| {
                        let should_close = app_for_close
                            .update(cx, |this, cx| {
                                if this.request_quit_or_confirm(cx) {
                                    this.shutdown_all_sessions_sync();
                                    true
                                } else {
                                    false
                                }
                            })
                            .unwrap_or(true);
                        if should_close {
                            cx.quit();
                        }
                        should_close
                    });
                    app
                },
            )
            .expect("failed to open Shellbay window");

        if let Ok(app_entity) = window_handle.entity(cx) {
            let app_for_quit = app_entity.downgrade();
            cx.on_app_quit(move |cx| {
                let _ = app_for_quit.update(cx, |this, _| {
                    this.shutdown_all_sessions_sync();
                });
                async {}
            })
            .detach();
        }

        #[cfg(target_os = "macos")]
        configure_zoom_to_fill_screen();
    });
}

/// Configures every open macOS `NSWindow` with `NSWindowCollectionBehaviorFullScreenNone`
/// so clicking the green maximize traffic-light control zooms the window to fill the visible
/// screen instead of entering native macOS Full Screen.
#[cfg(target_os = "macos")]
fn configure_zoom_to_fill_screen() {
    use std::ffi::{c_char, c_void};

    const FULL_SCREEN_PRIMARY: usize = 1 << 7;
    const FULL_SCREEN_AUXILIARY: usize = 1 << 8;
    const FULL_SCREEN_NONE: usize = 1 << 9;
    const FULL_SCREEN_ALLOWS_TILING: usize = 1 << 11;

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    type MsgSendId0 = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
    type MsgSendUsize0 = unsafe extern "C" fn(*mut c_void, *mut c_void) -> usize;
    type MsgSendIdUsize = unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void;
    type MsgSendVoidUsize = unsafe extern "C" fn(*mut c_void, *mut c_void, usize);

    // SAFETY: Called on the main AppKit thread right after `cx.open_window`. Each `objc_msgSend`
    // cast matches the exact Objective-C method signature on arm64/x86_64 macOS.
    unsafe {
        let send_id0: MsgSendId0 = std::mem::transmute(objc_msgSend as *const ());
        let send_usize0: MsgSendUsize0 = std::mem::transmute(objc_msgSend as *const ());
        let send_id_usize: MsgSendIdUsize = std::mem::transmute(objc_msgSend as *const ());
        let send_void_usize: MsgSendVoidUsize = std::mem::transmute(objc_msgSend as *const ());

        let ns_app_cls = objc_getClass(c"NSApplication".as_ptr());
        if ns_app_cls.is_null() {
            return;
        }
        let shared_app = send_id0(ns_app_cls, sel_registerName(c"sharedApplication".as_ptr()));
        if shared_app.is_null() {
            return;
        }
        let windows = send_id0(shared_app, sel_registerName(c"windows".as_ptr()));
        if windows.is_null() {
            return;
        }
        let count = send_usize0(windows, sel_registerName(c"count".as_ptr()));
        let sel_object_at = sel_registerName(c"objectAtIndex:".as_ptr());
        let sel_get_behavior = sel_registerName(c"collectionBehavior".as_ptr());
        let sel_set_behavior = sel_registerName(c"setCollectionBehavior:".as_ptr());

        for i in 0..count {
            let win = send_id_usize(windows, sel_object_at, i);
            if win.is_null() {
                continue;
            }
            let current = send_usize0(win, sel_get_behavior);
            let updated = (current
                & !(FULL_SCREEN_PRIMARY | FULL_SCREEN_AUXILIARY | FULL_SCREEN_ALLOWS_TILING))
                | FULL_SCREEN_NONE;
            send_void_usize(win, sel_set_behavior, updated);
        }
    }
}
