use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use adw::prelude::*;
use gtk::{
    Adjustment, Align, Box as GtkBox, Button, CheckButton, DropDown, Label, ListBox,
    Orientation, ProgressBar, Scale, ScrolledWindow, SelectionMode, Spinner,
};

use crate::download::{DownloadEvent, DownloadQueue, PARALLEL_MAX};
use crate::i18n::Lang;
use crate::models::{DownloadJob, DownloadStatus, PdfItem, Series};
use crate::prefs::Prefs;
use crate::search_debug;
use crate::vk::{self, BoardScanResume, SearchEngine, SearchOutcome, SearchProgress};

thread_local! {
    /// Live UI state for `--auto-search` (same path as the Search button).
    static UI_STATE: RefCell<Option<Rc<AppState>>> = const { RefCell::new(None) };
}

const APP_TITLE: &str = "VK PDF Downloader";
/// Fallback when Omarchy accent is unavailable (Adwaita suggested-action blue).
const FALLBACK_ACCENT: &str = "#3584e4";
const DONE_GREEN: &str = "#33d17a";
const FAIL_RED: &str = "#e01b24";
const TOAST_TIMEOUT_SECS: u32 = 4;
/// Approximate ActionRow height for sizing the series list.
const SERIES_ROW_HEIGHT: i32 = 56;
const SERIES_LIST_MAX_ROWS: i32 = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowPhase {
    Queued,
    Running,
    Paused,
    Done,
    Failed,
}

/// Saved board-scan cursor so Stop → Resume continues without re-scanning early pages.
#[derive(Clone)]
struct ScanCheckpoint {
    board_id: String,
    query: String,
    next_page: u32,
    total_pages: u32,
    /// `true` once at least one board-page progress event was received.
    in_board_scan: bool,
}

/// Two-stage search feedback: the board scan starts only if the engine came up empty.
enum SearchMsg {
    /// Board scan progress: `done` pages out of `total` (total may be 0 until known).
    BoardScan { done: u32, total: u32 },
    /// Matching series found during the board crawl (show immediately).
    SeriesFound(Series),
    Done(Result<SearchOutcome, String>),
}

struct AppState {
    nav: adw::NavigationView,
    lang: Cell<Lang>,
    search_engine: Cell<SearchEngine>,
    board_entry: adw::EntryRow,
    query_entry: adw::EntryRow,
    topic_url_entry: adw::EntryRow,
    vk_cookies_entry: adw::PasswordEntryRow,
    cookie_ok_icon: gtk::Image,
    cookie_status_box: GtkBox,
    cookie_status_icon: gtk::Image,
    cookie_status_label: Label,
    reload_cookies_btn: Button,
    download_dir_row: adw::ActionRow,
    search_engine_row: adw::ActionRow,
    lang_dropdown: DropDown,
    engine_dropdown: DropDown,
    search_btn: Button,
    search_form: adw::PreferencesGroup,
    parallel_label: Label,
    parallel_scale: Scale,
    series_heading: Label,
    series_scroll: ScrolledWindow,
    eta_label: Label,
    series_list: ListBox,
    series: RefCell<Vec<Series>>,
    pdf_list: ListBox,
    pdf_checks: RefCell<Vec<(CheckButton, PdfItem)>>,
    download_sel_btn: Button,
    selection_label: Label,
    select_all_btn: Button,
    select_none_btn: Button,
    topic_title: Label,
    current_series: RefCell<String>,
    topic_page: Rc<adw::NavigationPage>,
    downloads_page: Rc<adw::NavigationPage>,
    downloads_list: GtkBox,
    download_rows: RefCell<HashMap<u64, DownloadRowWidgets>>,
    clear_all_dl_btn: Button,
    clear_done_dl_btn: Button,
    open_folder_dl_btn: Button,
    open_dl_btn: Button,
    completed_secs: RefCell<Vec<f64>>,
    notify_sent: Cell<bool>,
    queue: Arc<DownloadQueue>,
    status: Label,
    status_topic: Label,
    status_downloads: Label,
    toast_overlay: adw::ToastOverlay,
    search_spinner: Spinner,
    search_busy: Cell<bool>,
    /// Stop was pressed; button shows Resume until a fresh search or abandon.
    search_paused: Cell<bool>,
    /// Set when the user opens a series mid-search; background work should stop.
    search_cancel: Arc<AtomicBool>,
    /// UI took over (opened a hit); ignore the eventual `Done` status rewrite.
    search_abandoned: Cell<bool>,
    /// Board-scan cursor for Stop → Resume.
    scan_checkpoint: RefCell<Option<ScanCheckpoint>>,
    /// Instant when board-scan progress first reported a known total.
    board_scan_started: Cell<Option<Instant>>,
    /// Start timestamp of the in-flight search (for the ephemeral debug log).
    search_started_ms: Cell<u64>,
    prefs: RefCell<Prefs>,
}

struct DownloadRowWidgets {
    root: GtkBox,
    bar: ProgressBar,
    status: Label,
    open_btn: Button,
    /// Morphs between Stop / Resume / Retry depending on `phase`.
    action_btn: Button,
    job: DownloadJob,
    started_at: Cell<Option<Instant>>,
    phase: Cell<RowPhase>,
    last_error: RefCell<Option<String>>,
}

/// Run a search with the current UI fields (prefs already loaded into entries).
/// Used by `--auto-search` so agents can drive the same path as a click.
pub fn maybe_auto_search() {
    UI_STATE.with(|cell| {
        if let Some(state) = cell.borrow().as_ref() {
            start_search(Rc::clone(state));
        }
    });
}

pub fn build_ui(app: &adw::Application) {
    load_app_css();

    let prefs = Prefs::load();
    let lang = prefs.lang();

    let download_dir = prefs.download_dir();
    let queue = DownloadQueue::start(download_dir.clone());
    queue.set_parallel_limit(prefs.parallel());
    // Prefer an already-saved cookie; otherwise scan local browsers (Brave/Chrome/…).
    let saved_cookies = crate::browser_cookies::discover_vk_cookie_header();
    queue.set_vk_cookies(saved_cookies.clone());

    let nav = adw::NavigationView::new();

    let board_entry = adw::EntryRow::builder()
        .title(lang.board_id())
        .text(&prefs.board_id)
        .build();
    let query_entry = adw::EntryRow::builder()
        .title(lang.search())
        .text(prefs.query.as_deref().unwrap_or("tintin"))
        .build();
    let topic_url_entry = adw::EntryRow::builder()
        .title(lang.topic_url())
        .build();
    let cookies_display = if saved_cookies.is_some() {
        if lang == crate::i18n::Lang::Fr {
            "•••• (auto depuis navigateur)"
        } else {
            "•••• (auto from browser)"
        }
    } else {
        ""
    };
    let vk_cookies_entry = adw::PasswordEntryRow::builder()
        .title(lang.vk_cookies())
        .text(cookies_display)
        .build();
    // Green check on the row itself (always findable next to the session field).
    let cookie_ok_icon = gtk::Image::from_icon_name("emblem-ok-symbolic");
    cookie_ok_icon.add_css_class("cookie-ok");
    cookie_ok_icon.set_pixel_size(18);
    cookie_ok_icon.set_tooltip_text(Some(lang.tip_cookie_status()));
    let reload_cookies_btn = Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(lang.tip_reload_cookies())
        .has_frame(false)
        .valign(Align::Center)
        .build();
    vk_cookies_entry.add_suffix(&reload_cookies_btn);
    vk_cookies_entry.add_suffix(&cookie_ok_icon);

    let cookie_status_label = Label::builder()
        .label(if saved_cookies.is_some() {
            lang.remixsid_auto_loaded()
        } else {
            lang.remixsid_missing()
        })
        .xalign(0.0)
        .wrap(true)
        .css_classes(if saved_cookies.is_some() {
            ["cookie-ok"]
        } else {
            ["cookie-missing"]
        })
        .build();
    let cookie_status_icon = gtk::Image::from_icon_name(if saved_cookies.is_some() {
        "emblem-ok-symbolic"
    } else {
        "dialog-warning-symbolic"
    });
    if saved_cookies.is_some() {
        cookie_status_icon.add_css_class("cookie-ok");
    } else {
        cookie_status_icon.add_css_class("cookie-missing");
    }
    let cookie_status_box = GtkBox::new(Orientation::Horizontal, 8);
    cookie_status_box.set_margin_top(8);
    cookie_status_box.set_margin_bottom(4);
    cookie_status_box.append(&cookie_status_icon);
    cookie_status_box.append(&cookie_status_label);
    let cookies_loaded = saved_cookies.is_some();
    cookie_ok_icon.set_visible(cookies_loaded);
    // Always show status (green OK or warning).
    cookie_status_box.set_visible(true);

    let download_dir_row = adw::ActionRow::builder()
        .title(lang.download_folder())
        .subtitle(download_dir.display().to_string())
        .activatable(true)
        .build();
    download_dir_row.add_suffix(&gtk::Image::from_icon_name("folder-symbolic"));

    let search_btn = Button::builder()
        .label(lang.search_btn())
        .css_classes(["suggested-action"])
        .build();
    let search_spinner = Spinner::new();

    let status = Label::builder()
        .label("")
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();

    let engine_dropdown = DropDown::from_strings(&["Bing", "Brave Search", "Google"]);
    engine_dropdown.set_selected(prefs.search_engine().index());
    engine_dropdown.set_valign(Align::Center);
    engine_dropdown.set_size_request(140, -1);
    let search_engine_row = adw::ActionRow::builder()
        .title(lang.search_engine())
        .activatable(false)
        .build();
    search_engine_row.add_suffix(&engine_dropdown);

    let search_form = adw::PreferencesGroup::new();
    search_form.set_title(lang.vk_board());
    search_form.add(&board_entry);
    search_form.add(&query_entry);
    search_form.add(&topic_url_entry);
    search_form.add(&download_dir_row);
    search_form.add(&search_engine_row);
    search_form.add(&vk_cookies_entry);

    let search_actions = GtkBox::new(Orientation::Horizontal, 8);
    search_actions.set_margin_top(12);
    search_actions.append(&search_btn);
    search_actions.append(&search_spinner);

    let parallel_label = Label::builder()
        .label(&lang.parallel(prefs.parallel()))
        .xalign(0.0)
        .build();
    let parallel_adj = Adjustment::new(
        prefs.parallel() as f64,
        1.0,
        PARALLEL_MAX as f64,
        1.0,
        1.0,
        0.0,
    );
    let parallel_scale = Scale::builder()
        .orientation(Orientation::Horizontal)
        .adjustment(&parallel_adj)
        .digits(0)
        .draw_value(false)
        .hexpand(true)
        .css_classes(["parallel-scale"])
        .build();
    parallel_scale.set_range(1.0, PARALLEL_MAX as f64);
    parallel_scale.set_value(prefs.parallel() as f64);
    for i in 1..=PARALLEL_MAX {
        parallel_scale.add_mark(i as f64, gtk::PositionType::Bottom, None);
    }
    let parallel_row = GtkBox::new(Orientation::Vertical, 4);
    parallel_row.append(&parallel_label);
    parallel_row.append(&parallel_scale);

    let search_page_box = GtkBox::new(Orientation::Vertical, 12);
    search_page_box.set_margin_top(16);
    search_page_box.set_margin_bottom(16);
    search_page_box.set_margin_start(16);
    search_page_box.set_margin_end(16);
    search_page_box.append(&search_form);
    search_page_box.append(&cookie_status_box);
    search_page_box.append(&search_actions);
    search_page_box.append(&parallel_row);
    search_page_box.append(&status);

    let series_list = ListBox::builder()
        .selection_mode(SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let series_scroll = ScrolledWindow::builder()
        .vexpand(false)
        .hexpand(true)
        .child(&series_list)
        .propagate_natural_height(true)
        .build();
    let series_heading = Label::builder().label(lang.series()).xalign(0.0).build();
    series_heading.set_visible(false);
    series_scroll.set_visible(false);
    search_page_box.append(&series_heading);
    search_page_box.append(&series_scroll);

    let search_page = adw::NavigationPage::builder()
        .title(APP_TITLE)
        .child(&adw::ToolbarView::builder().content(&search_page_box).build())
        .build();
    let search_header = adw::HeaderBar::new();
    if let Some(tv) = search_page.child().and_downcast::<adw::ToolbarView>() {
        tv.add_top_bar(&search_header);
    }

    let lang_dropdown = DropDown::from_strings(&["Français", "English"]);
    lang_dropdown.set_selected(lang.index());
    lang_dropdown.set_valign(Align::Center);
    lang_dropdown.set_size_request(130, -1);
    search_header.pack_start(&lang_dropdown);
    // Ensure start side is visible even with a long centered title.
    search_header.set_show_end_title_buttons(true);

    // Topic page
    let topic_title = Label::builder()
        .label("")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["title-2"])
        .build();
    let select_all_btn = Button::with_label(lang.select_all());
    let select_none_btn = Button::with_label(lang.select_none());
    let download_sel_btn = Button::builder()
        .label(&lang.download_selection(0))
        .css_classes(["suggested-action"])
        .build();
    let selection_label = Label::builder()
        .label(&lang.selection_count(0, 0))
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();
    let topic_actions = GtkBox::new(Orientation::Horizontal, 8);
    topic_actions.append(&select_all_btn);
    topic_actions.append(&select_none_btn);
    topic_actions.append(&download_sel_btn);

    let pdf_list = ListBox::builder()
        .selection_mode(SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let pdf_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .child(&pdf_list)
        .build();

    // Mirrors `status` so the current message stays visible on every page.
    let status_topic = Label::builder()
        .label("")
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();

    let topic_box = GtkBox::new(Orientation::Vertical, 12);
    topic_box.set_margin_top(16);
    topic_box.set_margin_bottom(16);
    topic_box.set_margin_start(16);
    topic_box.set_margin_end(16);
    topic_box.append(&topic_title);
    topic_box.append(&topic_actions);
    topic_box.append(&selection_label);
    topic_box.append(&status_topic);
    topic_box.append(&pdf_scroll);

    let topic_toolbar = adw::ToolbarView::builder().content(&topic_box).build();
    topic_toolbar.add_top_bar(&adw::HeaderBar::new());
    let topic_page = Rc::new(
        adw::NavigationPage::builder()
            .title(lang.topic())
            .tag("topic")
            .child(&topic_toolbar)
            .build(),
    );

    // Downloads page
    let downloads_list = GtkBox::new(Orientation::Vertical, 8);
    downloads_list.set_margin_top(8);
    downloads_list.set_margin_bottom(8);
    downloads_list.set_margin_start(8);
    downloads_list.set_margin_end(8);
    let dl_scroll = ScrolledWindow::builder()
        .vexpand(true)
        .child(&downloads_list)
        .build();
    let dl_box = GtkBox::new(Orientation::Vertical, 8);
    dl_box.set_margin_top(16);
    dl_box.set_margin_bottom(16);
    dl_box.set_margin_start(16);
    dl_box.set_margin_end(16);
    let eta_label = Label::builder()
        .label(lang.eta_idle())
        .halign(Align::Center)
        .hexpand(true)
        .justify(gtk::Justification::Center)
        .css_classes(["dim-label"])
        .build();
    let clear_all_dl_btn = Button::with_label(lang.hide_list());
    let clear_done_dl_btn = Button::with_label(lang.clear_done());
    let open_folder_dl_btn = Button::with_label(lang.open_download_folder());
    // Let header labels ellipsize so a narrow tiled window can still shrink.
    for b in [&clear_all_dl_btn, &clear_done_dl_btn, &open_folder_dl_btn] {
        b.set_can_shrink(true);
    }
    let status_downloads = Label::builder()
        .label("")
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();
    dl_box.append(&eta_label);
    dl_box.append(&status_downloads);
    dl_box.append(&dl_scroll);
    let dl_header = adw::HeaderBar::new();
    // pack_end: first packed sits furthest right.
    dl_header.pack_end(&open_folder_dl_btn);
    dl_header.pack_end(&clear_done_dl_btn);
    dl_header.pack_end(&clear_all_dl_btn);
    let dl_toolbar = adw::ToolbarView::builder().content(&dl_box).build();
    dl_toolbar.add_top_bar(&dl_header);
    let downloads_page = Rc::new(
        adw::NavigationPage::builder()
            .title(lang.downloads())
            .tag("downloads")
            .child(&dl_toolbar)
            .build(),
    );

    let open_dl_btn = Button::with_label(lang.downloads());
    open_dl_btn.set_can_shrink(true);
    search_header.pack_end(&open_dl_btn);

    nav.add(&search_page);

    let content = GtkBox::new(Orientation::Vertical, 0);
    content.append(&nav);

    let toast_overlay = adw::ToastOverlay::new();
    toast_overlay.set_child(Some(&content));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(APP_TITLE)
        .default_width(720)
        .default_height(640)
        .content(&toast_overlay)
        .build();

    let state = Rc::new(AppState {
        nav: nav.clone(),
        lang: Cell::new(lang),
        search_engine: Cell::new(prefs.search_engine()),
        board_entry,
        query_entry,
        topic_url_entry: topic_url_entry.clone(),
        vk_cookies_entry: vk_cookies_entry.clone(),
        cookie_ok_icon: cookie_ok_icon.clone(),
        cookie_status_box: cookie_status_box.clone(),
        cookie_status_icon: cookie_status_icon.clone(),
        cookie_status_label: cookie_status_label.clone(),
        reload_cookies_btn: reload_cookies_btn.clone(),
        download_dir_row: download_dir_row.clone(),
        search_engine_row: search_engine_row.clone(),
        lang_dropdown: lang_dropdown.clone(),
        engine_dropdown: engine_dropdown.clone(),
        search_btn: search_btn.clone(),
        search_form: search_form.clone(),
        parallel_label: parallel_label.clone(),
        parallel_scale: parallel_scale.clone(),
        series_heading: series_heading.clone(),
        series_scroll: series_scroll.clone(),
        eta_label,
        series_list: series_list.clone(),
        series: RefCell::new(Vec::new()),
        pdf_list: pdf_list.clone(),
        pdf_checks: RefCell::new(Vec::new()),
        download_sel_btn: download_sel_btn.clone(),
        selection_label,
        select_all_btn: select_all_btn.clone(),
        select_none_btn: select_none_btn.clone(),
        topic_title,
        current_series: RefCell::new(String::new()),
        topic_page: Rc::clone(&topic_page),
        downloads_page: Rc::clone(&downloads_page),
        downloads_list,
        download_rows: RefCell::new(HashMap::new()),
        clear_all_dl_btn: clear_all_dl_btn.clone(),
        clear_done_dl_btn: clear_done_dl_btn.clone(),
        open_folder_dl_btn: open_folder_dl_btn.clone(),
        open_dl_btn: open_dl_btn.clone(),
        completed_secs: RefCell::new(Vec::new()),
        notify_sent: Cell::new(false),
        queue: Arc::clone(&queue),
        status,
        status_topic,
        status_downloads,
        toast_overlay: toast_overlay.clone(),
        search_spinner,
        search_busy: Cell::new(false),
        search_paused: Cell::new(false),
        search_cancel: Arc::new(AtomicBool::new(false)),
        search_abandoned: Cell::new(false),
        scan_checkpoint: RefCell::new(None),
        board_scan_started: Cell::new(None),
        search_started_ms: Cell::new(0),
        prefs: RefCell::new(prefs),
    });

    UI_STATE.with(|cell| {
        *cell.borrow_mut() = Some(Rc::clone(&state));
    });

    {
        let state = Rc::clone(&state);
        lang_dropdown.connect_notify_local(Some("selected"), move |dropdown, _| {
            let lang = Lang::from_index(dropdown.selected());
            state.lang.set(lang);
            apply_language(&state);
            state.prefs.borrow_mut().set_lang(lang);
            save_prefs(&state);
        });
    }

    {
        let state = Rc::clone(&state);
        engine_dropdown.connect_notify_local(Some("selected"), move |dropdown, _| {
            let engine = SearchEngine::from_index(dropdown.selected());
            state.search_engine.set(engine);
            state.prefs.borrow_mut().set_search_engine(engine);
            save_prefs(&state);
        });
    }

    {
        let queue = Arc::clone(&queue);
        let state = Rc::clone(&state);
        parallel_scale.connect_value_changed(move |scale| {
            let n = scale.value().round() as usize;
            queue.set_parallel_limit(n);
            parallel_label.set_label(&state.lang.get().parallel(n));
            state.prefs.borrow_mut().parallel = n;
            save_prefs(&state);
        });
    }

    {
        let state = Rc::clone(&state);
        let board_entry = state.board_entry.clone();
        board_entry.connect_changed(move |row| {
            state.prefs.borrow_mut().board_id = row.text().to_string();
            save_prefs(&state);
            invalidate_pause_if_inputs_changed(&state);
        });
    }

    {
        let state = Rc::clone(&state);
        let cookies_entry = state.vk_cookies_entry.clone();
        cookies_entry.connect_changed(move |row| {
            let text = row.text().to_string();
            // Ignore the masked auto placeholder; only persist real pasted values.
            if text.contains("••••") {
                return;
            }
            crate::prefs::save_vk_cookies(&text);
            let cookies = if text.trim().is_empty() {
                crate::browser_cookies::discover_vk_cookie_header()
            } else {
                Some(text)
            };
            let loaded = cookies.is_some();
            state.queue.set_vk_cookies(cookies);
            update_cookie_status(&state, loaded);
        });
    }

    {
        let state = Rc::clone(&state);
        reload_cookies_btn.connect_clicked(move |_| {
            reload_browser_cookies(&state);
        });
    }

    {
        let state = Rc::clone(&state);
        search_btn.connect_clicked(move |_| {
            if state.search_busy.get() {
                cancel_search(&state);
            } else if state.search_paused.get() {
                resume_search(Rc::clone(&state));
            } else {
                start_search(Rc::clone(&state));
            }
        });
    }
    {
        let state = Rc::clone(&state);
        let board_entry = state.board_entry.clone();
        board_entry.connect_entry_activated(move |_| {
            let query = state.query_entry.text();
            let url = state.topic_url_entry.text();
            if !query.trim().is_empty() || !url.trim().is_empty() {
                if state.search_busy.get() {
                    return;
                }
                if state.search_paused.get() {
                    resume_search(Rc::clone(&state));
                } else {
                    start_search(Rc::clone(&state));
                }
            }
        });
    }
    {
        let state = Rc::clone(&state);
        let query_entry = state.query_entry.clone();
        query_entry.connect_entry_activated(move |_| {
            start_search(Rc::clone(&state));
        });
    }
    {
        let state = Rc::clone(&state);
        let topic_url_entry = state.topic_url_entry.clone();
        topic_url_entry.connect_entry_activated(move |_| {
            start_search(Rc::clone(&state));
        });
    }

    // Recherche ↔ URL : un seul champ rempli à la fois
    {
        let state = Rc::clone(&state);
        let query_entry = state.query_entry.clone();
        let topic_url_entry = state.topic_url_entry.clone();
        query_entry.connect_changed(move |row| {
            if !row.text().is_empty() && !topic_url_entry.text().is_empty() {
                topic_url_entry.set_text("");
            }
            invalidate_pause_if_inputs_changed(&state);
        });
    }
    {
        let query_entry = state.query_entry.clone();
        let topic_url_entry = state.topic_url_entry.clone();
        topic_url_entry.connect_changed(move |row| {
            if !row.text().is_empty() && !query_entry.text().is_empty() {
                query_entry.set_text("");
            }
        });
    }

    {
        let state = Rc::clone(&state);
        let window = window.clone();
        download_dir_row.connect_activated(move |_| {
            pick_download_dir(Rc::clone(&state), window.clone());
        });
    }

    {
        let state = Rc::clone(&state);
        open_dl_btn.connect_clicked(move |_| {
            push_page(&state.nav, state.downloads_page.upcast_ref());
        });
    }

    {
        let state = Rc::clone(&state);
        open_folder_dl_btn.connect_clicked(move |_| {
            open_download_folder(&state);
        });
    }

    {
        let state = Rc::clone(&state);
        clear_all_dl_btn.connect_clicked(move |_| {
            clear_download_rows(&state, false);
            show_status(&state, state.lang.get().list_cleared());
        });
    }
    {
        let state = Rc::clone(&state);
        clear_done_dl_btn.connect_clicked(move |_| {
            clear_download_rows(&state, true);
            show_status(&state, state.lang.get().finished_cleared());
        });
    }

    {
        let state = Rc::clone(&state);
        select_all_btn.connect_clicked(move |_| {
            for (cb, _) in state.pdf_checks.borrow().iter() {
                cb.set_active(true);
            }
            update_selection_count(&state);
        });
    }
    {
        let state = Rc::clone(&state);
        select_none_btn.connect_clicked(move |_| {
            for (cb, _) in state.pdf_checks.borrow().iter() {
                cb.set_active(false);
            }
            update_selection_count(&state);
        });
    }
    {
        let state = Rc::clone(&state);
        download_sel_btn.connect_clicked(move |_| {
            let selected: Vec<PdfItem> = state
                .pdf_checks
                .borrow()
                .iter()
                .filter(|(cb, _)| cb.is_active())
                .map(|(_, item)| item.clone())
                .collect();
            if selected.is_empty() {
                show_status(&state, state.lang.get().none_selected());
                return;
            }
            let series_name = state.current_series.borrow().clone();
            let jobs = state.queue.enqueue(&series_name, &selected);
            state.notify_sent.set(false);
            for job in &jobs {
                add_download_row(&state, job);
            }
            sort_download_rows(&state);
            refresh_eta(&state);
            push_page(&state.nav, state.downloads_page.upcast_ref());
        });
    }

    // Poll download events
    let state_poll = Rc::clone(&state);
    glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        let mut changed = false;
        let lang = state_poll.lang.get();
        while let Some(ev) = state_poll.queue.try_recv() {
            changed = true;
            match ev {
                DownloadEvent::Progress(p) => {
                    if let Some(row) = state_poll.download_rows.borrow().get(&p.id) {
                        if p.status != DownloadStatus::Failed {
                            row.status.set_tooltip_text(None);
                        }
                        match p.status {
                            DownloadStatus::Queued => {
                                row.phase.set(RowPhase::Queued);
                                row.status.set_label(lang.queued());
                                row.bar.set_fraction(0.0);
                                update_row_controls(lang, row);
                            }
                            DownloadStatus::Running => {
                                if row.started_at.get().is_none() {
                                    row.started_at.set(Some(Instant::now()));
                                }
                                if row.phase.get() != RowPhase::Running {
                                    row.phase.set(RowPhase::Running);
                                    row.bar.remove_css_class("download-failed");
                                    update_row_controls(lang, row);
                                }
                                if let Some(total) = p.total {
                                    if total > 0 {
                                        row.bar.set_fraction(p.downloaded as f64 / total as f64);
                                        row.status.set_label(&format!(
                                            "{} / {}",
                                            lang.human_bytes(p.downloaded),
                                            lang.human_bytes(total)
                                        ));
                                    } else {
                                        row.bar.pulse();
                                        row.status.set_label(&lang.human_bytes(p.downloaded));
                                    }
                                } else {
                                    row.bar.pulse();
                                    row.status.set_label(&format!(
                                        "{}…",
                                        lang.human_bytes(p.downloaded)
                                    ));
                                }
                            }
                            DownloadStatus::Done => {
                                if row.phase.get() != RowPhase::Done {
                                    if let Some(start) = row.started_at.get() {
                                        state_poll
                                            .completed_secs
                                            .borrow_mut()
                                            .push(start.elapsed().as_secs_f64().max(0.1));
                                    }
                                    row.phase.set(RowPhase::Done);
                                }
                                row.bar.set_fraction(1.0);
                                row.bar.remove_css_class("download-failed");
                                row.bar.add_css_class("download-done");
                                row.status.set_label(lang.done());
                                update_row_controls(lang, row);
                            }
                            DownloadStatus::Paused => {
                                row.phase.set(RowPhase::Paused);
                                row.started_at.set(None);
                                row.bar.remove_css_class("download-done");
                                row.bar.remove_css_class("download-failed");
                                if let Some(total) = p.total.filter(|t| *t > 0) {
                                    row.bar.set_fraction(p.downloaded as f64 / total as f64);
                                }
                                row.status.set_label(lang.paused());
                                update_row_controls(lang, row);
                            }
                            DownloadStatus::Failed => {
                                row.phase.set(RowPhase::Failed);
                                row.bar.set_fraction(0.0);
                                row.bar.remove_css_class("download-done");
                                row.bar.add_css_class("download-failed");
                                let code = p.error.unwrap_or_else(|| "unknown".into());
                                *row.last_error.borrow_mut() = Some(code.clone());
                                let msg = lang.failed(&lang.download_error(&code));
                                row.status.set_label(&msg);
                                row.status.set_tooltip_text(Some(&msg));
                                update_row_controls(lang, row);
                            }
                        }
                    }
                }
            }
        }
        if changed {
            sort_download_rows(&state_poll);
        }
        if changed || !state_poll.download_rows.borrow().is_empty() {
            refresh_eta(&state_poll);
            maybe_notify_batch_done(&state_poll);
        }
        glib::ControlFlow::Continue
    });

    apply_language(&state);
    window.present();

    // Retry cookie discovery after the GUI session is fully up (keyring / D-Bus).
    let state_cookies = Rc::clone(&state);
    glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
        if state_cookies.queue.vk_cookies().is_none() {
            reload_browser_cookies(&state_cookies);
        }
    });
}

fn save_prefs(state: &AppState) {
    state.prefs.borrow().save();
}

/// Set the status text on every page and raise a toast with the same message.
fn show_status(state: &AppState, msg: &str) {
    set_status_text(state, msg);
    if msg.is_empty() {
        return;
    }
    let toast = adw::Toast::new(msg);
    toast.set_timeout(TOAST_TIMEOUT_SECS);
    state.toast_overlay.add_toast(toast);
}

fn set_status_text(state: &AppState, msg: &str) {
    state.status.set_label(msg);
    state.status_topic.set_label(msg);
    state.status_downloads.set_label(msg);
}

fn update_cookie_status(state: &AppState, loaded: bool) {
    let lang = state.lang.get();
    state.cookie_ok_icon.set_visible(loaded);
    state.cookie_status_box.set_visible(true);
    state.cookie_status_label.remove_css_class("cookie-ok");
    state.cookie_status_label.remove_css_class("cookie-missing");
    state.cookie_status_icon.remove_css_class("cookie-ok");
    state.cookie_status_icon.remove_css_class("cookie-missing");
    if loaded {
        state
            .cookie_status_label
            .set_label(lang.remixsid_auto_loaded());
        state.cookie_status_label.add_css_class("cookie-ok");
        state
            .cookie_status_icon
            .set_icon_name(Some("emblem-ok-symbolic"));
        state.cookie_status_icon.add_css_class("cookie-ok");
    } else {
        state.cookie_status_label.set_label(lang.remixsid_missing());
        state.cookie_status_label.add_css_class("cookie-missing");
        state
            .cookie_status_icon
            .set_icon_name(Some("dialog-warning-symbolic"));
        state.cookie_status_icon.add_css_class("cookie-missing");
    }
}

fn reload_browser_cookies(state: &AppState) {
    let cookies = crate::browser_cookies::refresh_from_browsers();
    let loaded = cookies.is_some();
    state.queue.set_vk_cookies(cookies);
    if loaded {
        let mask = match state.lang.get() {
            Lang::Fr => "•••• (auto depuis navigateur)",
            Lang::En => "•••• (auto from browser)",
        };
        state.vk_cookies_entry.set_text(mask);
    }
    update_cookie_status(state, loaded);
}

fn apply_language(state: &AppState) {
    let lang = state.lang.get();

    state.board_entry.set_title(lang.board_id());
    state.query_entry.set_title(lang.search());
    state.topic_url_entry.set_title(lang.topic_url());
    state.vk_cookies_entry.set_title(lang.vk_cookies());
    update_cookie_status(state, state.queue.vk_cookies().is_some());
    state
        .reload_cookies_btn
        .set_tooltip_text(Some(lang.tip_reload_cookies()));
    state.download_dir_row.set_title(lang.download_folder());
    state.search_engine_row.set_title(lang.search_engine());
    if state.search_busy.get() {
        state.search_btn.set_label(lang.stop());
        state.search_btn.set_tooltip_text(Some(lang.tip_stop_search()));
    } else if state.search_paused.get() {
        state.search_btn.set_label(lang.resume_search());
        state
            .search_btn
            .set_tooltip_text(Some(lang.tip_resume_search()));
    } else {
        state.search_btn.set_label(lang.search_btn());
        state.search_btn.set_tooltip_text(Some(lang.tip_search_btn()));
    }
    state.search_form.set_title(lang.vk_board());

    let n = state.parallel_scale.value().round() as usize;
    state.parallel_label.set_label(&lang.parallel(n));
    state.series_heading.set_label(lang.series());

    state.select_all_btn.set_label(lang.select_all());
    state.select_none_btn.set_label(lang.select_none());
    update_selection_count(state);

    state.topic_page.set_title(lang.topic());
    state.downloads_page.set_title(lang.downloads());

    state.clear_all_dl_btn.set_label(lang.hide_list());
    state.clear_done_dl_btn.set_label(lang.clear_done());
    state
        .open_folder_dl_btn
        .set_label(lang.open_download_folder());
    state.open_dl_btn.set_label(lang.downloads());

    for row in state.download_rows.borrow().values() {
        row.open_btn.set_label(lang.open_folder());
        match row.phase.get() {
            RowPhase::Queued => row.status.set_label(lang.queued()),
            RowPhase::Paused => row.status.set_label(lang.paused()),
            RowPhase::Done => row.status.set_label(lang.done()),
            RowPhase::Failed => {
                if let Some(code) = row.last_error.borrow().clone() {
                    row.status
                        .set_label(&lang.failed(&lang.download_error(&code)));
                }
            }
            RowPhase::Running => {}
        }
        update_row_controls(lang, row);
    }

    refresh_eta(state);
    apply_tooltips(state);
}

fn apply_tooltips(state: &AppState) {
    let lang = state.lang.get();
    state.lang_dropdown.set_tooltip_text(Some(lang.tip_lang()));
    state.board_entry.set_tooltip_text(Some(lang.tip_board_id()));
    state.query_entry.set_tooltip_text(Some(lang.tip_search()));
    state
        .topic_url_entry
        .set_tooltip_text(Some(lang.tip_topic_url()));
    state
        .vk_cookies_entry
        .set_tooltip_text(Some(lang.tip_vk_cookies()));
    state
        .cookie_status_box
        .set_tooltip_text(Some(lang.tip_cookie_status()));
    state
        .cookie_status_label
        .set_tooltip_text(Some(lang.tip_cookie_status()));
    state
        .download_dir_row
        .set_tooltip_text(Some(lang.tip_download_folder()));
    state
        .search_engine_row
        .set_tooltip_text(Some(lang.tip_search_engine()));
    state
        .engine_dropdown
        .set_tooltip_text(Some(lang.tip_search_engine()));
    refresh_search_button(state);
    state
        .parallel_label
        .set_tooltip_text(Some(lang.tip_parallel()));
    state
        .parallel_scale
        .set_tooltip_text(Some(lang.tip_parallel()));
    state
        .series_heading
        .set_tooltip_text(Some(lang.tip_series_list()));
    state
        .series_list
        .set_tooltip_text(Some(lang.tip_series_list()));
    state
        .series_scroll
        .set_tooltip_text(Some(lang.tip_series_list()));
    state
        .open_dl_btn
        .set_tooltip_text(Some(lang.tip_downloads_nav()));
    state
        .open_folder_dl_btn
        .set_tooltip_text(Some(lang.tip_downloads_folder_label()));
    state
        .select_all_btn
        .set_tooltip_text(Some(lang.tip_select_all()));
    state
        .select_none_btn
        .set_tooltip_text(Some(lang.tip_select_none()));
    state
        .download_sel_btn
        .set_tooltip_text(Some(lang.tip_download_selection()));
    state
        .selection_label
        .set_tooltip_text(Some(lang.tip_selection_count()));
    state
        .clear_all_dl_btn
        .set_tooltip_text(Some(lang.tip_hide_list()));
    state
        .clear_done_dl_btn
        .set_tooltip_text(Some(lang.tip_clear_done()));
    state.eta_label.set_tooltip_text(Some(lang.tip_eta()));
    state.status.set_tooltip_text(Some(lang.tip_status()));
    state.status_topic.set_tooltip_text(Some(lang.tip_status()));
    state
        .status_downloads
        .set_tooltip_text(Some(lang.tip_status()));

    let mut child = state.series_list.first_child();
    while let Some(w) = child {
        w.set_tooltip_text(Some(lang.tip_series_row()));
        child = w.next_sibling();
    }
    let mut child = state.pdf_list.first_child();
    while let Some(w) = child {
        w.set_tooltip_text(Some(lang.tip_pdf_row()));
        child = w.next_sibling();
    }

    for row in state.download_rows.borrow().values() {
        row.open_btn
            .set_tooltip_text(Some(lang.tip_open_folder()));
        row.bar.set_tooltip_text(Some(lang.tip_progress()));
        update_row_controls(lang, row);
    }
}

/// Label, tooltip and visibility of a row's action buttons for its current phase.
fn update_row_controls(lang: Lang, row: &DownloadRowWidgets) {
    let (label, tip, visible) = match row.phase.get() {
        RowPhase::Queued | RowPhase::Running => (lang.stop(), lang.tip_stop(), true),
        RowPhase::Paused => (lang.resume(), lang.tip_resume(), true),
        RowPhase::Failed => (lang.retry(), lang.tip_retry(), true),
        RowPhase::Done => (lang.retry(), lang.tip_retry(), false),
    };
    row.action_btn.set_label(label);
    row.action_btn.set_tooltip_text(Some(tip));
    row.action_btn.set_visible(visible);
    row.action_btn.set_sensitive(visible);

    let done = row.phase.get() == RowPhase::Done;
    row.open_btn.set_visible(done);
    row.open_btn.set_sensitive(done);
}

fn push_page(nav: &adw::NavigationView, page: &adw::NavigationPage) {
    // Avoid duplicate push of same tag if already visible
    if let Some(tag) = page.tag() {
        if nav.find_page(&tag).is_some() {
            nav.pop_to_tag(&tag);
            return;
        }
    }
    nav.push(page);
}

fn start_search(state: Rc<AppState>) {
    begin_search(state, None);
}

fn resume_search(state: Rc<AppState>) {
    let resume = {
        let cp = state.scan_checkpoint.borrow();
        match cp.as_ref() {
            Some(cp) if cp.in_board_scan => {
                let board = state.board_entry.text().to_string();
                let query = state.query_entry.text().to_string();
                if board.trim() != cp.board_id.trim() || query.trim() != cp.query.trim() {
                    None
                } else {
                    Some(BoardScanResume {
                        next_page: cp.next_page,
                        total_pages: cp.total_pages,
                    })
                }
            }
            _ => None,
        }
    };
    if resume.is_none() {
        // Mid-web cancel or fields changed → full restart.
        state.search_paused.set(false);
        *state.scan_checkpoint.borrow_mut() = None;
        begin_search(state, None);
        return;
    }
    begin_search(state, resume);
}

fn begin_search(state: Rc<AppState>, resume: Option<BoardScanResume>) {
    let lang = state.lang.get();
    let url = state.topic_url_entry.text().trim().to_string();
    if resume.is_none() && !url.is_empty() {
        if !url.contains("topic-") {
            show_status(&state, lang.bad_topic_url());
            return;
        }
        let title = url
            .rsplit('/')
            .next()
            .unwrap_or("topic")
            .split('?')
            .next()
            .unwrap_or("topic")
            .to_string();
        let series = Series {
            title,
            url: url.clone(),
            topic_id: String::new(),
        };
        open_topic(state, series);
        return;
    }

    if state.search_busy.get() {
        return;
    }

    let board = state.board_entry.text().to_string();
    let query = state.query_entry.text().to_string();
    if board.trim().is_empty() {
        show_status(&state, lang.need_board());
        return;
    }
    if query.trim().is_empty() {
        show_status(&state, lang.need_query_or_url());
        return;
    }

    state.prefs.borrow_mut().query = Some(query.clone());
    save_prefs(&state);

    let is_resume = resume.is_some();
    state.search_paused.set(false);
    if !is_resume {
        *state.scan_checkpoint.borrow_mut() = None;
        clear_list(&state.series_list);
        state.series.borrow_mut().clear();
        update_series_panel(&state);
    }

    set_search_busy(&state, true);
    state.search_cancel.store(false, Ordering::SeqCst);
    state.search_abandoned.set(false);
    if !is_resume {
        state.board_scan_started.set(None);
    }
    let engine = state.search_engine.get();
    let engine_name = match engine {
        SearchEngine::Bing => "Bing",
        SearchEngine::Brave => "Brave Search",
        SearchEngine::Google => "Google",
    };
    if is_resume {
        if let Some(r) = resume {
            show_status(
                &state,
                &lang.searching_board_scan(r.next_page, r.total_pages.max(1), None),
            );
        }
    } else {
        show_status(&state, &lang.searching(engine_name));
    }

    let started_ms = if is_resume && state.search_started_ms.get() > 0 {
        state.search_started_ms.get()
    } else {
        let ms = search_debug::mark_running(&board, &query, engine);
        state.search_started_ms.set(ms);
        ms
    };
    let board_log = board.clone();
    let query_log = query.clone();
    let cancel = Arc::clone(&state.search_cancel);
    let cookies_for_search = state
        .queue
        .vk_cookies()
        .or_else(crate::browser_cookies::discover_vk_cookie_header);

    // Seed checkpoint so BoardScan updates have board/query even before first event.
    {
        let mut cp = state.scan_checkpoint.borrow_mut();
        if let Some(r) = resume {
            *cp = Some(ScanCheckpoint {
                board_id: board.clone(),
                query: query.clone(),
                next_page: r.next_page,
                total_pages: r.total_pages,
                in_board_scan: true,
            });
        } else {
            *cp = Some(ScanCheckpoint {
                board_id: board.clone(),
                query: query.clone(),
                next_page: 0,
                total_pages: 0,
                in_board_scan: false,
            });
        }
    }

    let (tx, rx) = async_channel::unbounded::<SearchMsg>();
    thread::spawn(move || {
        let scan_tx = tx.clone();
        let cookies = cookies_for_search;
        let res = vk::fetch_search(
            &board,
            &query,
            engine,
            &move |ev| match ev {
                SearchProgress::BoardPages { done, total } => {
                    let _ = scan_tx.send_blocking(SearchMsg::BoardScan { done, total });
                }
                SearchProgress::Series(s) => {
                    let _ = scan_tx.send_blocking(SearchMsg::SeriesFound(s));
                }
            },
            &cancel,
            resume,
            cookies.as_deref(),
        )
        .map_err(|e| e.to_string());
        let _ = tx.send_blocking(SearchMsg::Done(res));
    });

    let state2 = Rc::clone(&state);
    glib::spawn_future_local(async move {
        loop {
            let lang = state2.lang.get();
            match rx.recv().await {
                Ok(SearchMsg::BoardScan { done, total }) => {
                    if state2.search_abandoned.get() {
                        continue;
                    }
                    {
                        let mut cp = state2.scan_checkpoint.borrow_mut();
                        if let Some(cp) = cp.as_mut() {
                            cp.next_page = done;
                            cp.total_pages = total;
                            cp.in_board_scan = true;
                        }
                    }
                    if total > 0 && done > 0 && state2.board_scan_started.get().is_none() {
                        // Start the clock on the first completed page so remaining
                        // extrapolates from real page throughput (not idle before page 1).
                        state2.board_scan_started.set(Some(Instant::now()));
                    }
                    let remaining_secs = match (state2.board_scan_started.get(), done) {
                        (Some(started), d) if d > 0 && total > d => {
                            let elapsed = started.elapsed().as_secs_f64().max(0.001);
                            // remaining = elapsed_per_page × pages_left
                            let secs = elapsed * (total - d) as f64 / d as f64;
                            Some(secs.round().max(0.0) as u64)
                        }
                        (Some(_), d) if d >= total && total > 0 => Some(0),
                        _ => None,
                    };
                    // Progress updates frequently — status label only, no toast spam.
                    set_status_text(
                        &state2,
                        &lang.searching_board_scan(done, total, remaining_secs),
                    );
                }
                Ok(SearchMsg::SeriesFound(series)) => {
                    if state2.search_abandoned.get() {
                        continue;
                    }
                    upsert_series_row(&state2, series);
                }
                Ok(SearchMsg::Done(res)) => {
                    if state2.search_abandoned.get() {
                        // Log already marked cancelled at abort time; refresh with
                        // whatever the worker had collected if useful.
                        if let Ok(outcome) = res {
                            if !outcome.series.is_empty() {
                                let reason = "aborted by user (opened series mid-scan or Stop)";
                                search_debug::mark_cancelled(
                                    &board_log,
                                    &query_log,
                                    engine,
                                    started_ms,
                                    reason,
                                    &outcome.series,
                                );
                            }
                        }
                        break;
                    }
                    match res {
                        Ok(outcome) if outcome.cancelled => {
                            // Stop / pause: keep listed series and offer Resume.
                            state2.search_paused.set(true);
                            set_search_busy(&state2, false);
                            for s in outcome.series {
                                upsert_series_row(&state2, s);
                            }
                            update_series_panel(&state2);
                            search_debug::mark_cancelled(
                                &board_log,
                                &query_log,
                                engine,
                                started_ms,
                                "aborted by user (search paused — resumable)",
                                &state2.series.borrow(),
                            );
                            show_status(&state2, lang.search_cancelled());
                            break;
                        }
                        Ok(outcome) => {
                            set_search_busy(&state2, false);
                            state2.search_paused.set(false);
                            *state2.scan_checkpoint.borrow_mut() = None;
                            finish_search(&state2, &board_log, &query_log, started_ms, outcome)
                        }
                        Err(e) => {
                            set_search_busy(&state2, false);
                            state2.search_paused.set(false);
                            search_debug::mark_error(
                                &board_log,
                                &query_log,
                                engine,
                                started_ms,
                                &e,
                            );
                            show_status(&state2, &lang.error(&e));
                        }
                    }
                    break;
                }
                Err(_) => {
                    if !state2.search_abandoned.get() {
                        set_search_busy(&state2, false);
                        search_debug::mark_error(
                            &board_log,
                            &query_log,
                            engine,
                            started_ms,
                            "interrupted",
                        );
                        show_status(&state2, lang.search_interrupted());
                    }
                    break;
                }
            }
        }
    });
}

fn set_search_busy(state: &AppState, busy: bool) {
    state.search_busy.set(busy);
    state.search_spinner.set_spinning(busy);
    state.search_btn.set_sensitive(true);
    refresh_search_button(state);
    state.query_entry.set_sensitive(!busy);
    state.engine_dropdown.set_sensitive(!busy);
    state.board_entry.set_sensitive(!busy);
}

fn refresh_search_button(state: &AppState) {
    let lang = state.lang.get();
    if state.search_busy.get() {
        state.search_btn.set_label(lang.stop());
        state.search_btn.set_tooltip_text(Some(lang.tip_stop_search()));
        state.search_btn.remove_css_class("suggested-action");
        state.search_btn.add_css_class("destructive-action");
    } else if state.search_paused.get() {
        state.search_btn.set_label(lang.resume_search());
        state
            .search_btn
            .set_tooltip_text(Some(lang.tip_resume_search()));
        state.search_btn.remove_css_class("destructive-action");
        state.search_btn.add_css_class("suggested-action");
    } else {
        state.search_btn.set_label(lang.search_btn());
        state.search_btn.set_tooltip_text(Some(lang.tip_search_btn()));
        state.search_btn.remove_css_class("destructive-action");
        state.search_btn.add_css_class("suggested-action");
    }
}

fn invalidate_pause_if_inputs_changed(state: &AppState) {
    if !state.search_paused.get() || state.search_busy.get() {
        return;
    }
    let stale = match state.scan_checkpoint.borrow().as_ref() {
        Some(cp) => {
            let board = state.board_entry.text();
            let query = state.query_entry.text();
            board.trim() != cp.board_id.trim() || query.trim() != cp.query.trim()
        }
        None => true,
    };
    if stale {
        state.search_paused.set(false);
        *state.scan_checkpoint.borrow_mut() = None;
        refresh_search_button(state);
    }
}

/// User pressed Stop / Arrêter — pause web search and board scan (resumable).
fn cancel_search(state: &AppState) {
    state.search_paused.set(true);
    state.search_cancel.store(true, Ordering::SeqCst);
    set_search_busy(state, false);

    let board = state.board_entry.text().to_string();
    let query = state.query_entry.text().to_string();
    let engine = state.search_engine.get();
    let started = state.search_started_ms.get();
    let series = state.series.borrow().clone();
    search_debug::mark_cancelled(
        &board,
        &query,
        engine,
        started,
        "aborted by user (clicked Stop mid-search)",
        &series,
    );
    show_status(state, state.lang.get().search_cancelled());
}

/// Stop an in-flight search/scan so the user can open a progressive hit.
fn abandon_search(state: &AppState) {
    state.search_paused.set(false);
    *state.scan_checkpoint.borrow_mut() = None;
    request_search_cancel(
        state,
        "aborted by user (opened series mid-scan)",
    );
}

fn request_search_cancel(state: &AppState, reason: &str) {
    state.search_abandoned.set(true);
    state.search_cancel.store(true, Ordering::SeqCst);
    set_search_busy(state, false);

    let board = state.board_entry.text().to_string();
    let query = state.query_entry.text().to_string();
    let engine = state.search_engine.get();
    let started = state.search_started_ms.get();
    let series = state.series.borrow().clone();
    search_debug::mark_cancelled(&board, &query, engine, started, reason, &series);
}

fn finish_search(
    state: &Rc<AppState>,
    board_id: &str,
    query: &str,
    started_ms: u64,
    outcome: SearchOutcome,
) {
    let lang = state.lang.get();
    let fallback_note = if outcome.used_vk_session_search {
        Some(lang.vk_session_search_note())
    } else {
        outcome.used_board_fallback.then(|| match outcome.engine {
            SearchEngine::Bing => lang.board_fallback_bing(),
            SearchEngine::Google => lang.board_fallback_google(),
            SearchEngine::Brave => lang.board_fallback_brave(),
        })
    };

    let result_msg = if outcome.series.is_empty() {
        if state.queue.vk_cookies().is_some() {
            lang.no_series_with_session().to_string()
        } else {
            lang.no_series().to_string()
        }
    } else {
        lang.series_found(outcome.series.len())
    };
    let status_message = match fallback_note {
        Some(note) => format!("{note} {result_msg}"),
        None => result_msg,
    };
    show_status(state, &status_message);
    search_debug::mark_done(board_id, query, started_ms, &outcome, &status_message);

    // Progressive board hits are already listed; upsert covers web-only results too.
    for s in outcome.series {
        upsert_series_row(state, s);
    }
    update_series_panel(state);
}

fn update_series_panel(state: &AppState) {
    let n = state.series.borrow().len();
    let show = n > 0;
    state.series_heading.set_visible(show);
    state.series_scroll.set_visible(show);
    if !show {
        return;
    }
    let rows = (n as i32).clamp(1, SERIES_LIST_MAX_ROWS);
    let height = rows * SERIES_ROW_HEIGHT;
    state.series_scroll.set_min_content_height(height);
    state
        .series_scroll
        .set_max_content_height(SERIES_LIST_MAX_ROWS * SERIES_ROW_HEIGHT);
    // Grow with results until the max, then scroll inside the list.
    state.series_scroll.set_vexpand(n as i32 > SERIES_LIST_MAX_ROWS);
}

fn open_download_folder(state: &AppState) {
    let dir = state.queue.download_dir();
    let _ = std::fs::create_dir_all(&dir);
    match Command::new("xdg-open").arg(&dir).status() {
        Ok(s) if s.success() => {}
        _ => {
            show_status(
                state,
                &state.lang.get().error(&format!(
                    "could not open folder: {}",
                    dir.display()
                )),
            );
        }
    }
}

#[allow(deprecated)]
fn pick_download_dir(state: Rc<AppState>, window: adw::ApplicationWindow) {
    let lang = state.lang.get();
    // FileDialog uses the XDG portal (separate process) → our CSS can't reach "Select".
    // FileChooserDialog stays in-app so suggested-action gets the Omarchy accent.
    let dialog = gtk::FileChooserDialog::new(
        Some(lang.pick_folder_title()),
        Some(&window),
        gtk::FileChooserAction::SelectFolder,
        &[
            (lang.cancel(), gtk::ResponseType::Cancel),
            (lang.select(), gtk::ResponseType::Accept),
        ],
    );
    dialog.set_modal(true);
    if let Some(btn) = dialog.widget_for_response(gtk::ResponseType::Accept) {
        btn.add_css_class("suggested-action");
    }
    let _ = dialog.set_current_folder(Some(&gio::File::for_path(state.queue.download_dir())));

    dialog.connect_response(move |dialog, response| {
        if response == gtk::ResponseType::Accept {
            if let Some(path) = dialog.file().and_then(|f| f.path()) {
                let lang = state.lang.get();
                state.queue.set_download_dir(path.clone());
                let text = path.display().to_string();
                state.download_dir_row.set_subtitle(&text);
                state.prefs.borrow_mut().download_dir = text.clone();
                save_prefs(&state);
                show_status(&state, &lang.folder_set(&text));
            }
        }
        dialog.close();
    });
    dialog.present();
}

fn upsert_series_row(state: &Rc<AppState>, series: Series) {
    if state.series.borrow().iter().any(|s| s.url == series.url) {
        return;
    }
    state.series.borrow_mut().push(series.clone());
    add_series_row(state, &series);
    update_series_panel(state);
}

fn add_series_row(state: &Rc<AppState>, series: &Series) {
    let row = adw::ActionRow::builder()
        .title(&series.title)
        .subtitle(&series.url)
        .activatable(true)
        .use_markup(false)
        .build();
    row.set_tooltip_text(Some(state.lang.get().tip_series_row()));
    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));

    let state_cb = Rc::clone(state);
    let series = series.clone();
    row.connect_activated(move |_| {
        if state_cb.search_busy.get() {
            abandon_search(&state_cb);
        }
        open_topic(Rc::clone(&state_cb), series.clone());
    });
    state.series_list.append(&row);
}

fn open_topic(state: Rc<AppState>, series: Series) {
    let lang = state.lang.get();
    show_status(&state, lang.loading_topic());
    state.topic_title.set_label(&series.title);
    *state.current_series.borrow_mut() = series.title.clone();
    clear_list(&state.pdf_list);
    state.pdf_checks.borrow_mut().clear();
    update_selection_count(&state);
    push_page(&state.nav, state.topic_page.upcast_ref());

    let url = series.url.clone();
    let (tx, rx) = async_channel::unbounded::<Result<Vec<PdfItem>, String>>();
    thread::spawn(move || {
        let res = vk::fetch_topic(&url).map_err(|e| e.to_string());
        let _ = tx.send_blocking(res);
    });

    let state2 = Rc::clone(&state);
    glib::spawn_future_local(async move {
        let lang = state2.lang.get();
        match rx.recv().await {
            Ok(Ok(items)) => {
                if items.is_empty() {
                    show_status(&state2, lang.no_pdfs());
                } else {
                    show_status(&state2, &lang.pdfs_found(items.len()));
                    for item in items {
                        add_pdf_row(&state2, item);
                    }
                }
            }
            Ok(Err(e)) => show_status(&state2, &lang.topic_error(&e)),
            Err(_) => show_status(&state2, lang.load_interrupted()),
        }
    });
}

fn add_pdf_row(state: &Rc<AppState>, item: PdfItem) {
    let lang = state.lang.get();
    let check = CheckButton::builder().active(true).build();
    check.set_tooltip_text(Some(lang.tip_pdf_row()));
    let row = adw::ActionRow::builder()
        .title(&item.title)
        .subtitle(item.size_label.as_deref().unwrap_or(&item.url))
        .activatable(true)
        .use_markup(false)
        .build();
    row.set_tooltip_text(Some(lang.tip_pdf_row()));
    row.add_prefix(&check);
    {
        let check = check.clone();
        row.connect_activated(move |_| {
            check.set_active(!check.is_active());
        });
    }
    {
        let state = Rc::clone(state);
        check.connect_toggled(move |_| {
            update_selection_count(&state);
        });
    }
    state.pdf_checks.borrow_mut().push((check, item));
    state.pdf_list.append(&row);
    update_selection_count(state);
}

fn update_selection_count(state: &AppState) {
    let lang = state.lang.get();
    let total = state.pdf_checks.borrow().len();
    let selected = state
        .pdf_checks
        .borrow()
        .iter()
        .filter(|(cb, _)| cb.is_active())
        .count();
    state
        .selection_label
        .set_label(&lang.selection_count(selected, total));
    state
        .download_sel_btn
        .set_label(&lang.download_selection(selected));
}

fn add_download_row(state: &Rc<AppState>, job: &DownloadJob) {
    let lang = state.lang.get();
    let bar = ProgressBar::builder().show_text(true).fraction(0.0).build();
    // Errors can embed long CDN URLs: ellipsize so the row buttons stay on screen.
    let status = Label::builder()
        .label(lang.queued())
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .width_chars(1)
        .css_classes(["dim-label"])
        .build();
    let open_btn = Button::builder()
        .label(lang.open_folder())
        .sensitive(false)
        .visible(false)
        .tooltip_text(lang.tip_open_folder())
        .build();
    let action_btn = Button::builder()
        .label(lang.stop())
        .tooltip_text(lang.tip_stop())
        .build();
    bar.set_tooltip_text(Some(lang.tip_progress()));
    {
        let dest = job.dest.clone();
        let state = Rc::clone(state);
        open_btn.connect_clicked(move |_| {
            if let Err(e) = reveal_in_file_manager(&dest) {
                let msg = state.lang.get().cannot_open_folder(&e);
                show_status(&state, &msg);
            }
        });
    }
    {
        let state = Rc::clone(state);
        let id = job.id;
        action_btn.connect_clicked(move |_| {
            let lang = state.lang.get();
            let retry_job = {
                let rows = state.download_rows.borrow();
                let Some(row) = rows.get(&id) else {
                    return;
                };
                match row.phase.get() {
                    RowPhase::Queued | RowPhase::Running => {
                        state.queue.cancel_job(id);
                        return;
                    }
                    RowPhase::Done => return,
                    RowPhase::Paused | RowPhase::Failed => {
                        row.phase.set(RowPhase::Queued);
                        row.started_at.set(None);
                        row.status.set_label(lang.queued());
                        row.bar.remove_css_class("download-failed");
                        update_row_controls(lang, row);
                        row.job.clone()
                    }
                }
            };
            state.notify_sent.set(false);
            // Same id and dest: the queue picks up the existing `.part` file.
            state.queue.requeue(retry_job);
        });
    }

    let footer = GtkBox::new(Orientation::Horizontal, 8);
    footer.append(&status);
    footer.append(&action_btn);
    footer.append(&open_btn);

    let box_ = GtkBox::new(Orientation::Vertical, 4);
    box_.append(
        &Label::builder()
            .label(&job.title)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .build(),
    );
    box_.append(&bar);
    box_.append(&footer);
    box_.set_halign(Align::Fill);
    state.downloads_list.append(&box_);
    state.download_rows.borrow_mut().insert(
        job.id,
        DownloadRowWidgets {
            root: box_,
            bar,
            status,
            open_btn,
            action_btn,
            job: job.clone(),
            started_at: Cell::new(None),
            phase: Cell::new(RowPhase::Queued),
            last_error: RefCell::new(None),
        },
    );
}

/// Display order: finished first, then active, then not started, failures last.
fn phase_rank(phase: RowPhase) -> u8 {
    match phase {
        RowPhase::Done => 0,
        RowPhase::Running => 1,
        RowPhase::Paused => 2,
        RowPhase::Queued => 3,
        RowPhase::Failed => 4,
    }
}

/// Reorder the download rows by phase, keeping enqueue order within a phase.
fn sort_download_rows(state: &AppState) {
    let rows = state.download_rows.borrow();
    let mut order: Vec<(u8, u64, &GtkBox)> = rows
        .iter()
        .map(|(id, w)| (phase_rank(w.phase.get()), *id, &w.root))
        .collect();
    order.sort_by_key(|(rank, id, _)| (*rank, *id));
    let mut prev: Option<&GtkBox> = None;
    for (_, _, root) in order {
        // Skip no-op moves so GTK doesn't relayout an already sorted list.
        let already = match prev {
            None => root.prev_sibling().is_none(),
            Some(p) => root.prev_sibling().as_ref() == Some(p.upcast_ref::<gtk::Widget>()),
        };
        if !already {
            state.downloads_list.reorder_child_after(root, prev);
        }
        prev = Some(root);
    }
}

fn clear_download_rows(state: &AppState, only_done: bool) {
    let mut rows = state.download_rows.borrow_mut();
    let ids: Vec<u64> = if only_done {
        rows.iter()
            .filter(|(_, w)| w.phase.get() == RowPhase::Done)
            .map(|(id, _)| *id)
            .collect()
    } else {
        rows.keys().copied().collect()
    };
    for id in ids {
        if let Some(row) = rows.remove(&id) {
            state.downloads_list.remove(&row.root);
        }
    }
    drop(rows);
    if !only_done {
        state.completed_secs.borrow_mut().clear();
        state.notify_sent.set(false);
    }
    refresh_eta(state);
}

fn refresh_eta(state: &AppState) {
    let lang = state.lang.get();
    let rows = state.download_rows.borrow();
    let total = rows.len();
    if total == 0 {
        state.eta_label.set_label(lang.eta_idle());
        return;
    }
    let done = rows
        .values()
        .filter(|r| r.phase.get() == RowPhase::Done)
        .count();
    let failed = rows
        .values()
        .filter(|r| r.phase.get() == RowPhase::Failed)
        .count();
    // Paused rows need a user action, so they never count towards the ETA.
    let paused = rows
        .values()
        .filter(|r| r.phase.get() == RowPhase::Paused)
        .count();
    let remaining = total.saturating_sub(done + failed + paused);
    drop(rows);

    if remaining == 0 {
        state
            .eta_label
            .set_label(&lang.eta_done(done, total, failed));
        return;
    }

    let times = state.completed_secs.borrow();
    if times.is_empty() {
        state
            .eta_label
            .set_label(&lang.eta_waiting(done, total));
        return;
    }
    let avg = times.iter().sum::<f64>() / times.len() as f64;
    drop(times);

    // Wall-clock: remaining files / parallel slots × avg per-file duration
    let parallel = state.queue.parallel_limit().max(1) as f64;
    let eta_secs = avg * remaining as f64 / parallel;
    state.eta_label.set_label(&lang.eta_running(
        &lang.format_duration(eta_secs),
        done,
        total,
        &lang.format_duration(avg),
    ));
}

fn maybe_notify_batch_done(state: &AppState) {
    let rows = state.download_rows.borrow();
    if rows.is_empty() || state.notify_sent.get() {
        return;
    }
    let all_terminal = rows.values().all(|r| {
        matches!(
            r.phase.get(),
            RowPhase::Done | RowPhase::Failed | RowPhase::Paused
        )
    });
    if !all_terminal {
        return;
    }
    let ok = rows
        .values()
        .filter(|r| r.phase.get() == RowPhase::Done)
        .count();
    let any_active_left = rows
        .values()
        .any(|r| matches!(r.phase.get(), RowPhase::Paused));
    drop(rows);
    // Wait until nothing is still paused/running before celebrating a finished batch.
    if any_active_left || ok == 0 {
        return;
    }
    state.notify_sent.set(true);
    let msg = state.lang.get().notify_done(ok);
    show_status(state, &msg);
    notify_downloads_done(state.lang.get(), ok, &state.queue.download_dir());
}

fn notify_downloads_done(lang: Lang, count: usize, download_dir: &Path) {
    let msg = lang.notify_done(count);
    let hint = lang.notify_done_click_hint();
    let _ = std::fs::create_dir_all(download_dir);
    let dir = download_dir.to_path_buf();

    // Omarchy: click runs --exec (xdg-open on the user-configured download folder).
    let sent = Command::new("omarchy-notification-send")
        .arg("--app-name")
        .arg(APP_TITLE)
        .arg("-u")
        .arg("normal")
        .arg("-i")
        .arg("folder-download")
        .arg(&msg)
        .arg(hint)
        .arg("--exec")
        .arg("xdg-open")
        .arg(&dir)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if sent {
        return;
    }

    // Fallback: notify-send actions + wait in a background thread.
    let msg2 = msg.clone();
    thread::spawn(move || {
        let output = Command::new("notify-send")
            .args([
                "-a",
                APP_TITLE,
                "-i",
                "folder-download",
                "-A",
                "default=Open",
                "--wait",
                APP_TITLE,
                &msg2,
            ])
            .output();
        let action = output
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        if action == "default" || action == "0" {
            let _ = Command::new("xdg-open").arg(&dir).status();
        }
    });
}

fn load_app_css() {
    let accent = resolve_omarchy_accent().unwrap_or_else(|| FALLBACK_ACCENT.to_string());
    let fg = contrasting_fg(&accent);
    let css = format!(
        r#"
@define-color accent_color {accent};
@define-color accent_bg_color {accent};
@define-color accent_fg_color {fg};
button.suggested-action {{
  background-image: none;
  background-color: {accent};
  color: {fg};
  border-color: {accent};
}}
button.suggested-action:hover {{
  background-image: none;
  background-color: {accent};
  opacity: 0.92;
}}
button.suggested-action:active {{
  background-image: none;
  background-color: {accent};
  opacity: 0.85;
}}
progressbar > trough > progress {{
  background-image: none;
  background-color: {accent};
}}
progressbar.download-done > trough > progress {{
  background-image: none;
  background-color: {DONE_GREEN};
}}
progressbar.download-failed > trough > progress {{
  background-image: none;
  background-color: {FAIL_RED};
}}
scale.parallel-scale > trough > highlight {{
  background-image: none;
  background-color: {accent};
  min-height: 6px;
  border-radius: 999px;
}}
scale.parallel-scale > trough {{
  min-height: 6px;
  border-radius: 999px;
}}
scale.parallel-scale > slider {{
  background-image: none;
  background-color: {accent};
  border-color: {accent};
  min-width: 18px;
  min-height: 18px;
  margin: -6px;
}}
.cookie-ok {{
  color: {DONE_GREEN};
}}
image.cookie-ok {{
  color: {DONE_GREEN};
}}
.cookie-missing {{
  color: {FAIL_RED};
}}
image.cookie-missing {{
  color: {FAIL_RED};
}}
"#
    );
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&css);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

/// Omarchy "contrast" color = theme `accent` (e.g. Matte Black orange).
fn resolve_omarchy_accent() -> Option<String> {
    if let Ok(out) = Command::new("omarchy-theme-color").arg("accent").output() {
        if out.status.success() {
            if let Some(c) = normalize_hex(String::from_utf8_lossy(&out.stdout).trim()) {
                return Some(c);
            }
        }
    }
    let home = std::env::var_os("HOME")?;
    let path = PathBuf::from(home)
        .join(".local/state/omarchy/current/theme/colors.toml");
    let text = std::fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("accent") {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let val = rest.trim().trim_matches('"').trim_matches('\'');
                if let Some(c) = normalize_hex(val) {
                    return Some(c);
                }
            }
        }
    }
    None
}

fn normalize_hex(s: &str) -> Option<String> {
    let s = s.trim();
    if !s.starts_with('#') {
        return None;
    }
    let hex = &s[1..];
    match hex.len() {
        3 => {
            let mut out = String::from('#');
            for c in hex.chars() {
                out.push(c);
                out.push(c);
            }
            if out[1..].chars().all(|c| c.is_ascii_hexdigit()) {
                Some(out.to_ascii_lowercase())
            } else {
                None
            }
        }
        6 | 8 if hex.chars().all(|c| c.is_ascii_hexdigit()) => {
            Some(format!("#{}", &hex[..6]).to_ascii_lowercase())
        }
        _ => None,
    }
}

fn contrasting_fg(hex: &str) -> &'static str {
    let rgb = parse_hex_rgb(hex).unwrap_or((0x35, 0x84, 0xe4));
    let (r, g, b) = (
        rgb.0 as f64 / 255.0,
        rgb.1 as f64 / 255.0,
        rgb.2 as f64 / 255.0,
    );
    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if lum > 0.55 {
        "#1a1a1a"
    } else {
        "#ffffff"
    }
}

fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let h = hex.trim().strip_prefix('#')?;
    if h.len() < 6 {
        return None;
    }
    Some((
        u8::from_str_radix(&h[0..2], 16).ok()?,
        u8::from_str_radix(&h[2..4], 16).ok()?,
        u8::from_str_radix(&h[4..6], 16).ok()?,
    ))
}

/// Open the parent folder with the file pre-selected (FreeDesktop ShowItems / nautilus --select).
fn reveal_in_file_manager(path: &Path) -> Result<(), String> {
    let path = if path.exists() {
        path.canonicalize().map_err(|e| e.to_string())?
    } else {
        return Err("fichier introuvable".into());
    };
    let uri = format!("file://{}", path.to_string_lossy());

    let dbus_ok = Command::new("dbus-send")
        .args([
            "--session",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
            &format!("array:string:{uri}"),
            "string:",
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if dbus_ok {
        return Ok(());
    }

    let nautilus_ok = Command::new("nautilus")
        .args(["--select", path.to_str().unwrap_or("")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if nautilus_ok {
        return Ok(());
    }

    if let Some(parent) = path.parent() {
        let _ = Command::new("xdg-open").arg(parent).status();
        return Ok(());
    }

    Err("aucun gestionnaire de fichiers trouvé".into())
}

fn clear_list(list: &ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}