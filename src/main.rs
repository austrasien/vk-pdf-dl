mod browser_cookies;
mod download;
mod i18n;
mod models;
mod prefs;
mod search_debug;
mod ui;
mod vk;

use std::sync::atomic::{AtomicBool, Ordering};

use adw::prelude::*;

/// Set when launched with `--auto-search` or `VK_PDF_DL_AUTO_SEARCH=1`.
static AUTO_SEARCH: AtomicBool = AtomicBool::new(false);

fn env_auto_search() -> bool {
    matches!(
        std::env::var("VK_PDF_DL_AUTO_SEARCH").as_deref(),
        Ok("1") | Ok("true") | Ok("yes")
    )
}

fn main() {
    // Strip our flags before GApplication sees argv (avoids "Unknown option").
    let mut args: Vec<String> = std::env::args().collect();
    let diagnose = args.iter().any(|a| a == "--diagnose-cookies");
    let cli_auto = args.iter().any(|a| a == "--auto-search");
    let probe_idx = args.iter().position(|a| a == "--probe-doc");
    let probe_url = probe_idx.and_then(|i| args.get(i + 1).cloned());
    args.retain(|a| a != "--auto-search" && a != "--diagnose-cookies" && a != "--probe-doc");
    if let Some(ref u) = probe_url {
        args.retain(|a| a != u);
    }

    if diagnose {
        println!("{}", browser_cookies::diagnose_cookies());
        return;
    }

    if let Some(url) = probe_url {
        print!("{}", download::probe_doc_download(&url));
        return;
    }

    if cli_auto || env_auto_search() {
        AUTO_SEARCH.store(true, Ordering::SeqCst);
    }

    let app = adw::Application::builder()
        .application_id("org.omarchy.VkPdfDl")
        .build();

    app.connect_activate(|app| {
        let first = app.windows().is_empty();
        if first {
            ui::build_ui(app);
        }
        if AUTO_SEARCH.swap(false, Ordering::SeqCst) {
            // Same path as clicking Search: entries already filled from prefs.
            glib::idle_add_local_once(|| {
                ui::maybe_auto_search();
            });
        }
    });

    app.connect_shutdown(|_| {
        search_debug::clear();
    });

    app.run_with_args(&args);
}
