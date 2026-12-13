//! Web browser of the overlay: every tab is a WebKitGTK webview laid over the overlay page
//!
//! Tauri's child webviews can't be placed freely on Linux, they are stacked in the window's box, so the
//! overlay page is moved into a `GtkOverlay` and each tab's webview is an overlay child that the overlay's
//! `get-child-position` places exactly over the browser window's content area. Outside a tab, input goes to the overlay page. The tabs are
//! plain web pages without any access to Fream's commands. GTK objects only live on the main thread

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use gtk::prelude::*;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use webkit2gtk::{
    CookieManagerExt, CookiePersistentStorage, LoadEvent, URIRequestExt, WebContext,
    WebContextExt, WebView, WebViewExt, WebsiteDataManager,
};

/// Browser tab with its webview
struct Tab {
    webview: WebView,
    bounds: gtk::Rectangle,
}

/// GTK layer holding the tabs
#[derive(Default)]
struct BrowserLayer {
    overlay: Option<gtk::Overlay>,
    context: Option<WebContext>,
    tabs: HashMap<String, Tab>,
}

/// Helper Method: Webview of a tab
///
/// # Arguments
/// * `tab` - tab id
///
/// # Returns
/// WebView, None if closed
fn webview_of(tab: &str) -> Option<WebView> {
    LAYER.with(|l| l.borrow().tabs.get(tab).map(|t| t.webview.clone()))
}

thread_local! {
    static LAYER: RefCell<BrowserLayer> = RefCell::new(BrowserLayer::default());
}

/// Tab change for the UI
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserTabEvent {
    tab: String,
    url: Option<String>,
    title: Option<String>,
    loading: Option<bool>,
}

/// Moves the overlay page, the only child of the window's `vbox` into a `GtkOverlay`, so tabs can be laid over it
/// The `GtkOverlay` replaces the vbox as the window's child: Tauri's handler for resizing undecorated windows
/// expects page -> parent -> `gtk::Window` and panics, unwrap on a click otherwise
/// Main thread, before the window is realized
///
/// # Arguments
/// * `window` - &gtk::ApplicationWindow
/// * `vbox` - &gtk::Box
///
/// # Returns
/// Result<(), String>
///
/// # Errors
/// Err with the reason when it fails
pub fn install(window: &gtk::ApplicationWindow, vbox: &gtk::Box) -> Result<(), String> {
    let children = vbox.children();
    let page = children.first().ok_or("overlay window has no webview")?.clone();
    vbox.remove(&page);
    window.remove(vbox);
    let overlay = gtk::Overlay::new();
    overlay.add(&page);
    // Each tab gets exactly its rectangle, margins / size requests are only hints GTK may exceed
    overlay.connect_get_child_position(|_, widget| {
        LAYER.with(|l| {
            let layer = l.try_borrow().ok()?;
            layer.tabs.values().find(|t| t.webview.upcast_ref::<gtk::Widget>() == widget).map(|t| t.bounds)
        })
    });
    window.add(&overlay);
    overlay.show_all();
    LAYER.with(|l| l.borrow_mut().overlay = Some(overlay));
    Ok(())
}

/// Helper Method: Cookies / logins of the overlay browser survive between sessions, apart from Fream's own storage
///
/// # Arguments
/// * `app` - &AppHandle
///
/// # Returns
/// WebContext
fn context(app: &AppHandle) -> WebContext {
    LAYER.with(|l| {
        let mut layer = l.borrow_mut();
        if let Some(ctx) = &layer.context {
            return ctx.clone();
        }
        let dir: Option<PathBuf> = app.path().app_data_dir().ok().map(|d| d.join("overlay-browser"));
        let ctx = match &dir {
            Some(dir) => {
                // Service worker registrations must not outlive the session: with WebKitGTK 2.54 a page whose
                // worker was registered in an earlier overlay process never finishes loading again (measured:
                // YouTube stays white, "loading" with ~30 elements, on every visit after the first session, fresh
                // or without this directory it loads in < 5 s), pages register their worker again on the next
                // visit, cookies, logins and local storage are kept, no WebKit process uses the directory yet
                let _ = std::fs::remove_dir_all(dir.join("data").join("serviceworkers"));
                let manager = WebsiteDataManager::builder()
                    .base_data_directory(dir.join("data").to_string_lossy().to_string())
                    .base_cache_directory(dir.join("cache").to_string_lossy().to_string())
                    .build();
                let ctx = WebContext::with_website_data_manager(&manager);
                if let Some(cookies) = ctx.cookie_manager() {
                    let _ = std::fs::create_dir_all(dir);
                    cookies.set_persistent_storage(
                        &dir.join("cookies.sqlite").to_string_lossy(),
                        CookiePersistentStorage::Sqlite,
                    );
                }
                ctx
            }
            None => WebContext::default().unwrap_or_else(WebContext::new),
        };
        layer.context = Some(ctx.clone());
        ctx
    })
}

/// Helper Method: Sends a tab event
///
/// # Arguments
/// * `app` - app handle
/// * `event` - event
fn emit(app: &AppHandle, event: BrowserTabEvent) {
    let _ = app.emit("overlay://browser-tab", event);
}

/// Helper Method: GTK rectangle in whole pixels
///
/// # Arguments
/// * `x` - left
/// * `y` - top
/// * `width` - width
/// * `height` - height
///
/// # Returns
/// gtk::Rectangle
fn rectangle(x: f64, y: f64, width: f64, height: f64) -> gtk::Rectangle {
    gtk::Rectangle::new(
        x.max(0.0).round() as i32,
        y.max(0.0).round() as i32,
        width.max(1.0).round() as i32,
        height.max(1.0).round() as i32,
    )
}

/// Opens a tab, or navigates it if it exists, main thread
///
/// # Arguments
/// * `app` - &AppHandle
/// * `tab` - &str
/// * `url` - &str
/// * `x` - f64
/// * `y` - f64
/// * `width` - f64
/// * `height` - f64
pub fn open(app: &AppHandle, tab: &str, url: &str, x: f64, y: f64, width: f64, height: f64) {
    if let Some(existing) = webview_of(tab) {
        existing.load_uri(url);
        return;
    }
    let Some(overlay) = LAYER.with(|l| l.borrow().overlay.clone()) else {
        eprintln!("[Overlay] browser layer not installed");
        return;
    };
    let webview = WebView::with_context(&context(app));

    let (a, t) = (app.clone(), tab.to_string());
    webview.connect_title_notify(move |wv| {
        emit(&a, BrowserTabEvent { tab: t.clone(), url: None, title: wv.title().map(|s| s.to_string()), loading: None });
    });
    let (a, t) = (app.clone(), tab.to_string());
    webview.connect_uri_notify(move |wv| {
        emit(&a, BrowserTabEvent { tab: t.clone(), url: wv.uri().map(|s| s.to_string()), title: None, loading: None });
    });
    let (a, t) = (app.clone(), tab.to_string());
    webview.connect_load_changed(move |wv, event| {
        let loading = !matches!(event, LoadEvent::Finished);
        emit(&a, BrowserTabEvent { tab: t.clone(), url: wv.uri().map(|s| s.to_string()), title: None, loading: Some(loading) });
    });
    // target=_blank / window.open: a new tab instead of a new, invisible window
    let a = app.clone();
    webview.connect_create(move |_wv, action| {
        let action = action.clone();
        if let Some(uri) = action.request().and_then(|r| r.uri()) {
            let _ = a.emit("overlay://browser-new-tab", uri.to_string());
        }
        None
    });

    LAYER.with(|l| {
        l.borrow_mut()
            .tabs
            .insert(tab.to_string(), Tab { webview: webview.clone(), bounds: rectangle(x, y, width, height) })
    });
    overlay.add_overlay(&webview);
    webview.show();
    webview.load_uri(url);
}

/// Position / size over the browser window's content area and whether the tab is shown, main thread
///
/// # Arguments
/// * `tab` - &str
/// * `x` - f64
/// * `y` - f64
/// * `width` - f64
/// * `height` - f64
/// * `visible` - bool
pub fn set_bounds(tab: &str, x: f64, y: f64, width: f64, height: f64, visible: bool) {
    let webview = LAYER.with(|l| {
        let mut layer = l.borrow_mut();
        let entry = layer.tabs.get_mut(tab)?;
        entry.bounds = rectangle(x, y, width, height);
        Some(entry.webview.clone())
    });
    let Some(webview) = webview else { return };
    if visible {
        webview.show();
        webview.queue_resize();
    } else {
        webview.hide();
    }
}

/// Loads a URL
///
/// # Arguments
/// * `tab` - tab id
/// * `url` - URL
pub fn navigate(tab: &str, url: &str) {
    if let Some(webview) = webview_of(tab) {
        webview.load_uri(url);
    }
}

/// Back, forward or reload
///
/// # Arguments
/// * `tab` - tab id
/// * `action` - back, forward or reload
pub fn action(tab: &str, action: &str) {
    let Some(webview) = webview_of(tab) else { return };
    match action {
        "back" => webview.go_back(),
        "forward" => webview.go_forward(),
        "reload" => webview.reload(),
        "stop" => webview.stop_loading(),
        _ => {}
    }
}

/// Closes a tab
///
/// # Arguments
/// * `tab` - tab id
pub fn close(tab: &str) {
    let removed = LAYER.with(|l| l.borrow_mut().tabs.remove(tab));
    if let (Some(removed), Some(overlay)) = (removed, LAYER.with(|l| l.borrow().overlay.clone())) {
        removed.webview.stop_loading();
        overlay.remove(&removed.webview);
    }
}
