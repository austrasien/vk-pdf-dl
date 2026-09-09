#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Fr,
    En,
}

impl Lang {
    pub fn from_index(i: u32) -> Self {
        if i == 1 {
            Self::En
        } else {
            Self::Fr
        }
    }

    pub fn index(self) -> u32 {
        match self {
            Self::Fr => 0,
            Self::En => 1,
        }
    }

    pub fn board_id(self) -> &'static str {
        "Board ID"
    }

    pub fn search(self) -> &'static str {
        match self {
            Self::Fr => "Recherche",
            Self::En => "Search",
        }
    }

    pub fn topic_url(self) -> &'static str {
        match self {
            Self::Fr => "Ou coller une URL de topic VK",
            Self::En => "Or paste a VK topic URL",
        }
    }

    pub fn download_folder(self) -> &'static str {
        match self {
            Self::Fr => "Dossier de téléchargement",
            Self::En => "Download folder",
        }
    }

    pub fn search_btn(self) -> &'static str {
        match self {
            Self::Fr => "Rechercher",
            Self::En => "Search",
        }
    }

    pub fn search_engine(self) -> &'static str {
        match self {
            Self::Fr => "Moteur de recherche",
            Self::En => "Search engine",
        }
    }

    pub fn vk_cookies(self) -> &'static str {
        match self {
            Self::Fr => "Session VK (auto navigateur)",
            Self::En => "VK session (auto from browser)",
        }
    }

    pub fn remixsid_auto_loaded(self) -> &'static str {
        match self {
            Self::Fr => "Cookie remixsid chargé automatiquement",
            Self::En => "Remixsid cookie automatically loaded",
        }
    }

    pub fn remixsid_missing(self) -> &'static str {
        match self {
            Self::Fr => {
                "Cookie non trouvé (keyring / Brave). Clique « Recharger depuis le navigateur », ou colle remixsid à la main."
            }
            Self::En => {
                "Cookie not found (keyring / Brave). Click “Reload from browser”, or paste remixsid manually."
            }
        }
    }

    pub fn reload_cookies(self) -> &'static str {
        match self {
            Self::Fr => "Recharger depuis le navigateur",
            Self::En => "Reload from browser",
        }
    }

    pub fn vk_board(self) -> &'static str {
        "VK Board"
    }

    pub fn parallel(self, n: usize) -> String {
        match self {
            Self::Fr => format!("Téléchargements parallèles : {n}"),
            Self::En => format!("Parallel downloads: {n}"),
        }
    }

    pub fn series(self) -> &'static str {
        match self {
            Self::Fr => "Séries",
            Self::En => "Series",
        }
    }

    pub fn select_all(self) -> &'static str {
        match self {
            Self::Fr => "Tout",
            Self::En => "All",
        }
    }

    pub fn select_none(self) -> &'static str {
        match self {
            Self::Fr => "Rien",
            Self::En => "None",
        }
    }

    pub fn download_selection(self, n: usize) -> String {
        match self {
            Self::Fr => format!("Télécharger la sélection ({n})"),
            Self::En => format!("Download selection ({n})"),
        }
    }

    pub fn selection_count(self, selected: usize, total: usize) -> String {
        match self {
            Self::Fr => {
                let noun = if selected <= 1 {
                    "fichier sélectionné"
                } else {
                    "fichiers sélectionnés"
                };
                format!("{selected} / {total} {noun}")
            }
            Self::En => {
                let noun = if selected <= 1 {
                    "file selected"
                } else {
                    "files selected"
                };
                format!("{selected} / {total} {noun}")
            }
        }
    }

    pub fn topic(self) -> &'static str {
        "Topic"
    }

    pub fn downloads(self) -> &'static str {
        match self {
            Self::Fr => "Téléchargements",
            Self::En => "Downloads",
        }
    }

    #[allow(dead_code)]
    pub fn folder_prefix(self, path: &str) -> String {
        match self {
            Self::Fr => format!("Dossier : {path}"),
            Self::En => format!("Folder: {path}"),
        }
    }

    pub fn eta_idle(self) -> &'static str {
        match self {
            Self::Fr => "ETA : —",
            Self::En => "ETA: —",
        }
    }

    /// Hiding the list only removes rows from the UI; downloads keep running.
    pub fn hide_list(self) -> &'static str {
        match self {
            Self::Fr => "Masquer la liste",
            Self::En => "Hide list",
        }
    }

    pub fn clear_done(self) -> &'static str {
        match self {
            Self::Fr => "Masquer les terminés",
            Self::En => "Hide finished",
        }
    }

    pub fn queued(self) -> &'static str {
        match self {
            Self::Fr => "En file…",
            Self::En => "Queued…",
        }
    }

    pub fn paused(self) -> &'static str {
        match self {
            Self::Fr => "En pause — reprise possible",
            Self::En => "Paused — can be resumed",
        }
    }

    pub fn stop(self) -> &'static str {
        match self {
            Self::Fr => "Arrêter",
            Self::En => "Stop",
        }
    }

    pub fn resume_search(self) -> &'static str {
        match self {
            Self::Fr => "Reprendre la recherche",
            Self::En => "Resume search",
        }
    }

    pub fn resume(self) -> &'static str {
        match self {
            Self::Fr => "Reprendre",
            Self::En => "Resume",
        }
    }

    pub fn retry(self) -> &'static str {
        match self {
            Self::Fr => "Réessayer",
            Self::En => "Retry",
        }
    }

    pub fn done(self) -> &'static str {
        match self {
            Self::Fr => "Terminé",
            Self::En => "Done",
        }
    }

    pub fn failed(self, err: &str) -> String {
        match self {
            Self::Fr => format!("Échec: {err}"),
            Self::En => format!("Failed: {err}"),
        }
    }

    pub fn open_folder(self) -> &'static str {
        match self {
            Self::Fr => "Ouvrir dossier",
            Self::En => "Open folder",
        }
    }

    pub fn open_download_folder(self) -> &'static str {
        match self {
            Self::Fr => "Ouvrir le dossier de téléchargement",
            Self::En => "Open download folder",
        }
    }

    pub fn list_cleared(self) -> &'static str {
        match self {
            Self::Fr => {
                "Liste masquée. Les téléchargements en cours continuent et les fichiers restent sur le disque."
            }
            Self::En => {
                "List hidden. Running downloads keep going and files stay on disk."
            }
        }
    }

    pub fn finished_cleared(self) -> &'static str {
        match self {
            Self::Fr => "Téléchargements terminés masqués. Les fichiers restent sur le disque.",
            Self::En => "Finished downloads hidden. Files stay on disk.",
        }
    }

    pub fn none_selected(self) -> &'static str {
        match self {
            Self::Fr => "Aucune BD sélectionnée.",
            Self::En => "No comics selected.",
        }
    }

    pub fn bad_topic_url(self) -> &'static str {
        match self {
            Self::Fr => "Colle une URL du type https://vk.ru/topic-203785966_…",
            Self::En => "Paste a URL like https://vk.ru/topic-203785966_…",
        }
    }

    pub fn need_board(self) -> &'static str {
        match self {
            Self::Fr => "Indique un board ID.",
            Self::En => "Enter a board ID.",
        }
    }

    pub fn need_query_or_url(self) -> &'static str {
        match self {
            Self::Fr => "Saisis une recherche ou colle une URL de topic.",
            Self::En => "Enter a search query or paste a topic URL.",
        }
    }

    pub fn searching(self, engine: &str) -> String {
        match self {
            Self::Fr => format!("Recherche ({engine})…"),
            Self::En => format!("Searching ({engine})…"),
        }
    }

    pub fn no_series(self) -> &'static str {
        match self {
            Self::Fr => {
                "Aucun topic trouvé. (Sans login, la recherche parcourt toutes les pages du board — vérifie l’orthographe.)"
            }
            Self::En => {
                "No topic found. (Without login, search scans all board pages — check spelling.)"
            }
        }
    }

    pub fn no_series_with_session(self) -> &'static str {
        match self {
            Self::Fr => {
                "Aucun topic trouvé avec ta session VK. Vérifie l’orthographe ou le board."
            }
            Self::En => {
                "No topic found with your VK session. Check spelling or the board ID."
            }
        }
    }

    pub fn vk_session_search_note(self) -> &'static str {
        match self {
            Self::Fr => "Recherche board VK (session) :",
            Self::En => "VK board search (session):",
        }
    }

    pub fn series_found(self, n: usize) -> String {
        match self {
            Self::Fr => format!("{n} série(s) trouvée(s)."),
            Self::En => format!("{n} series found."),
        }
    }

    /// Shown while the board scan runs after the engine returned nothing.
    /// `remaining_secs` is estimated time left to finish (not total duration).
    pub fn searching_board_scan(self, done: u32, total: u32, remaining_secs: Option<u64>) -> String {
        if total == 0 {
            return match self {
                Self::Fr => "Scan du board VK…".into(),
                Self::En => "Scanning the VK board…".into(),
            };
        }
        let pct = ((done as u64 * 100) / total.max(1) as u64).min(100);
        let left = remaining_secs
            .map(|s| match self {
                Self::Fr => format!(", reste {}", format_eta(s)),
                Self::En => format!(", {} left", format_eta(s)),
            })
            .unwrap_or_default();
        match self {
            Self::Fr => format!("Scan du board VK… {done}/{total} pages ({pct} %{left})"),
            Self::En => format!("Scanning VK board… {done}/{total} pages ({pct}%{left})"),
        }
    }

    pub fn search_cancelled(self) -> &'static str {
        match self {
            Self::Fr => "Recherche en pause. Clique « Reprendre la recherche » pour continuer au même endroit.",
            Self::En => "Search paused. Click “Resume search” to continue where you left off.",
        }
    }

    pub fn board_fallback_bing(self) -> &'static str {
        match self {
            Self::Fr => "Aucun résultat Bing — scan du board VK à la place.",
            Self::En => "No Bing results — scanned the VK board instead.",
        }
    }

    pub fn board_fallback_google(self) -> &'static str {
        match self {
            Self::Fr => {
                "Aucun résultat web — scan du board VK à la place."
            }
            Self::En => {
                "No web results — scanned the VK board instead."
            }
        }
    }

    pub fn board_fallback_brave(self) -> &'static str {
        match self {
            Self::Fr => {
                "Aucun résultat web — scan du board VK à la place."
            }
            Self::En => "No web results — scanned the VK board instead.",
        }
    }

    /// Translate a stable error code emitted by the download queue.
    pub fn download_error(self, code: &str) -> String {
        if let Some(msg) = code.strip_prefix("http:") {
            return match self {
                Self::Fr => format!("Erreur réseau : {msg}"),
                Self::En => format!("Network error: {msg}"),
            };
        }
        if let Some(msg) = code.strip_prefix("io:") {
            return match self {
                Self::Fr => format!("Erreur disque : {msg}"),
                Self::En => format!("Disk error: {msg}"),
            };
        }
        match (self, code) {
            (Self::Fr, "html_instead_of_pdf") => {
                "Réponse HTML au lieu d’un PDF (lien VK invalide ou aperçu).".into()
            }
            (Self::En, "html_instead_of_pdf") => {
                "Got HTML instead of a PDF (invalid VK link or preview).".into()
            }
            (Self::Fr, "empty_file") => "Fichier vide renvoyé par VK.".into(),
            (Self::En, "empty_file") => "VK returned an empty file.".into(),
            (Self::Fr, "no_doc_url") => {
                "Impossible d’extraire le lien du document (lien expiré ou aperçu HTML).".into()
            }
            (Self::En, "no_doc_url") => {
                "Could not extract the document link (expired link or HTML preview).".into()
            }
            (Self::Fr, "vk_login_required") => {
                "Session VK refusée ou expirée. Ouvre vk.ru dans Brave/Chrome, connecte-toi, ouvre un PDF une fois, puis clique « Recharger depuis le navigateur » et Retry.".into()
            }
            (Self::En, "vk_login_required") => {
                "VK session rejected or expired. Open vk.ru in Brave/Chrome, sign in, open a PDF once, then click “Reload from browser” and Retry.".into()
            }
            (Self::Fr, "cancelled") => "Téléchargement arrêté.".into(),
            (Self::En, "cancelled") => "Download stopped.".into(),
            (Self::Fr, other) => format!("Erreur inconnue ({other})."),
            (Self::En, other) => format!("Unknown error ({other})."),
        }
    }

    pub fn error(self, e: &str) -> String {
        match self {
            Self::Fr => format!("Erreur: {e}"),
            Self::En => format!("Error: {e}"),
        }
    }

    pub fn search_interrupted(self) -> &'static str {
        match self {
            Self::Fr => "Recherche interrompue.",
            Self::En => "Search interrupted.",
        }
    }

    pub fn folder_set(self, path: &str) -> String {
        match self {
            Self::Fr => format!("Dossier de téléchargement : {path}"),
            Self::En => format!("Download folder: {path}"),
        }
    }

    pub fn loading_topic(self) -> &'static str {
        match self {
            Self::Fr => "Chargement du topic…",
            Self::En => "Loading topic…",
        }
    }

    pub fn no_pdfs(self) -> &'static str {
        match self {
            Self::Fr => "Aucun PDF trouvé sur ce topic.",
            Self::En => "No PDFs found on this topic.",
        }
    }

    pub fn pdfs_found(self, n: usize) -> String {
        match self {
            Self::Fr => format!("{n} PDF trouvé(s)."),
            Self::En => format!("{n} PDF(s) found."),
        }
    }

    pub fn topic_error(self, e: &str) -> String {
        match self {
            Self::Fr => format!("Erreur topic: {e}"),
            Self::En => format!("Topic error: {e}"),
        }
    }

    pub fn load_interrupted(self) -> &'static str {
        match self {
            Self::Fr => "Chargement interrompu.",
            Self::En => "Loading interrupted.",
        }
    }

    pub fn cannot_open_folder(self, e: &str) -> String {
        match self {
            Self::Fr => format!("Impossible d’ouvrir le dossier: {e}"),
            Self::En => format!("Could not open folder: {e}"),
        }
    }

    pub fn pick_folder_title(self) -> &'static str {
        match self {
            Self::Fr => "Dossier de téléchargement",
            Self::En => "Download folder",
        }
    }

    pub fn cancel(self) -> &'static str {
        match self {
            Self::Fr => "Annuler",
            Self::En => "Cancel",
        }
    }

    pub fn select(self) -> &'static str {
        match self {
            Self::Fr => "Sélectionner",
            Self::En => "Select",
        }
    }

    pub fn eta_done(self, done: usize, total: usize, failed: usize) -> String {
        match self {
            Self::Fr => {
                let fail = if failed > 0 {
                    format!(" ({failed} échec(s))")
                } else {
                    String::new()
                };
                format!("Terminé — {done}/{total} fichier(s){fail}")
            }
            Self::En => {
                let fail = if failed > 0 {
                    format!(" ({failed} failed)")
                } else {
                    String::new()
                };
                format!("Finished — {done}/{total} file(s){fail}")
            }
        }
    }

    pub fn eta_waiting(self, done: usize, total: usize) -> String {
        match self {
            Self::Fr => format!("ETA : calcul après le 1er fichier… ({done}/{total})"),
            Self::En => format!("ETA: waiting for first file… ({done}/{total})"),
        }
    }

    pub fn eta_running(self, eta: &str, done: usize, total: usize, avg: &str) -> String {
        match self {
            Self::Fr => format!("ETA : {eta} · {done}/{total} terminé(s) · moy. {avg}/fichier"),
            Self::En => format!("ETA: {eta} · {done}/{total} done · avg {avg}/file"),
        }
    }

    pub fn notify_done(self, count: usize) -> String {
        match self {
            Self::Fr => format!("{count} fichiers téléchargés avec succès."),
            Self::En => format!("{count} files downloaded successfully."),
        }
    }

    pub fn notify_done_click_hint(self) -> &'static str {
        match self {
            Self::Fr => "Clique pour ouvrir le dossier de téléchargement.",
            Self::En => "Click to open the download folder.",
        }
    }

    pub fn format_duration(self, secs: f64) -> String {
        let secs = secs.max(0.0).round() as u64;
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let s = secs % 60;
        match self {
            Self::Fr => {
                if h > 0 {
                    format!("{h} h {m:02} min")
                } else if m > 0 {
                    format!("{m} min {s:02} s")
                } else {
                    format!("{s} s")
                }
            }
            Self::En => {
                if h > 0 {
                    format!("{h} h {m:02} min")
                } else if m > 0 {
                    format!("{m} min {s:02} s")
                } else {
                    format!("{s} s")
                }
            }
        }
    }

    pub fn human_bytes(self, n: u64) -> String {
        const KB: f64 = 1024.0;
        const MB: f64 = KB * 1024.0;
        const GB: f64 = MB * 1024.0;
        let n = n as f64;
        match self {
            Self::Fr => {
                if n >= GB {
                    format!("{:.2} Go", n / GB)
                } else if n >= MB {
                    format!("{:.1} Mo", n / MB)
                } else if n >= KB {
                    format!("{:.0} Ko", n / KB)
                } else {
                    format!("{n:.0} o")
                }
            }
            Self::En => {
                if n >= GB {
                    format!("{:.2} GB", n / GB)
                } else if n >= MB {
                    format!("{:.1} MB", n / MB)
                } else if n >= KB {
                    format!("{:.0} KB", n / KB)
                } else {
                    format!("{n:.0} B")
                }
            }
        }
    }

    // —— Tooltips ——

    pub fn tip_lang(self) -> &'static str {
        match self {
            Self::Fr => {
                "Langue de l’interface. Change immédiatement tous les textes de l’application (français ou anglais)."
            }
            Self::En => {
                "Interface language. Instantly switches every label and message in the app (French or English)."
            }
        }
    }

    pub fn tip_board_id(self) -> &'static str {
        match self {
            Self::Fr => {
                "Identifiant numérique du board VK (groupe). Exemple : 203785966 pour « Au Phil Des Bulles ». Utilisé pour limiter la recherche aux topics de ce board. Entrée lance la recherche si le champ Recherche ou l’URL de topic est rempli."
            }
            Self::En => {
                "Numeric VK board (group) ID. Example: 203785966 for “Au Phil Des Bulles”. Restricts search to topics on this board. Press Enter to search when Search or the topic URL field is filled."
            }
        }
    }

    pub fn tip_search(self) -> &'static str {
        match self {
            Self::Fr => {
                "Mot-clé recherché dans les titres des topics (ex. « tintin »). Remplit ce champ vide automatiquement le champ URL, et inversement. Entrée lance la recherche."
            }
            Self::En => {
                "Keyword matched against topic titles (e.g. “tintin”). Filling this clears the URL field, and vice versa. Press Enter to search."
            }
        }
    }

    pub fn tip_topic_url(self) -> &'static str {
        match self {
            Self::Fr => {
                "Colle une URL de topic VK (ex. https://vk.ru/topic-203785966_…). Ouvre directement ce topic sans passer par la recherche. Vide le champ Recherche si tu saisis ici. Entrée charge le topic."
            }
            Self::En => {
                "Paste a VK topic URL (e.g. https://vk.ru/topic-203785966_…). Opens that topic directly, skipping search. Clears the Search field when you type here. Press Enter to load."
            }
        }
    }

    pub fn tip_download_folder(self) -> &'static str {
        match self {
            Self::Fr => {
                "Dossier où les PDF sont enregistrés (un sous-dossier par série). Clique pour choisir un autre dossier via le sélecteur de fichiers."
            }
            Self::En => {
                "Folder where PDFs are saved (one subfolder per series). Click to pick another folder with the system file chooser."
            }
        }
    }

    pub fn tip_search_engine(self) -> &'static str {
        match self {
            Self::Fr => {
                "Bing est le plus fiable en HTTP (Google/Brave bloquent souvent les bots). La recherche utilise Bing en premier, puis le moteur choisi si besoin."
            }
            Self::En => {
                "Bing is the most reliable over plain HTTP (Google/Brave often block bots). Search tries Bing first, then the selected engine if needed."
            }
        }
    }

    pub fn tip_vk_cookies(self) -> &'static str {
        match self {
            Self::Fr => {
                "Rempli automatiquement depuis Brave/Chrome/Firefox si tu es connecté à VK. Tu peux aussi coller remixsid=… à la main."
            }
            Self::En => {
                "Filled automatically from Brave/Chrome/Firefox when you’re logged into VK. You can also paste remixsid=… manually."
            }
        }
    }

    pub fn tip_search_btn(self) -> &'static str {
        match self {
            Self::Fr => {
                "Lance la recherche de séries sur le board (via le moteur choisi), ou charge le topic si une URL est collée. Pendant une recherche devient Arrêter ; après pause devient Reprendre la recherche."
            }
            Self::En => {
                "Starts series search on the board (via the selected engine), or loads the topic if a URL is pasted. Becomes Stop while searching; after a pause becomes Resume search."
            }
        }
    }

    pub fn tip_stop_search(self) -> &'static str {
        match self {
            Self::Fr => {
                "Met la recherche en pause (web ou scan du board). Les séries déjà trouvées restent affichées. Le bouton passe à « Reprendre la recherche » pour continuer à la page où le scan s’est arrêté."
            }
            Self::En => {
                "Pauses the current web search or board scan. Series already found stay listed. The button becomes “Resume search” to continue from the page where the scan stopped."
            }
        }
    }

    pub fn tip_resume_search(self) -> &'static str {
        match self {
            Self::Fr => {
                "Reprend le scan du board VK exactement à la page où tu as cliqué Arrêter, sans effacer les résultats déjà listés. Si tu as changé Board ID ou Recherche, une nouvelle recherche repart de zéro."
            }
            Self::En => {
                "Resumes the VK board scan at the exact page where you clicked Stop, without clearing series already listed. If you changed Board ID or Search, a fresh search starts from scratch."
            }
        }
    }

    pub fn tip_parallel(self) -> &'static str {
        match self {
            Self::Fr => {
                "Nombre de téléchargements PDF simultanés (1 à 10). Plus élevé = plus rapide si la bande passante le permet, mais peut saturer ta connexion ou être limité par VK."
            }
            Self::En => {
                "Number of simultaneous PDF downloads (1–10). Higher is faster if bandwidth allows, but may saturate your link or hit VK limits."
            }
        }
    }

    pub fn tip_series_list(self) -> &'static str {
        match self {
            Self::Fr => {
                "Liste des séries trouvées. Masquée tant qu’aucun résultat n’est disponible. Clique une ligne pour ouvrir le topic. La hauteur s’adapte au nombre de résultats (puis défile)."
            }
            Self::En => {
                "List of series found. Hidden until at least one result appears. Click a row to open the topic. Height grows with the result count (then scrolls)."
            }
        }
    }

    pub fn tip_series_row(self) -> &'static str {
        match self {
            Self::Fr => "Ouvrir ce topic et lister les documents PDF qu’il contient.",
            Self::En => "Open this topic and list the PDF documents it contains.",
        }
    }

    pub fn tip_downloads_nav(self) -> &'static str {
        match self {
            Self::Fr => {
                "Affiche la file de téléchargements : progression, ETA, ouverture du dossier pour chaque fichier terminé."
            }
            Self::En => {
                "Shows the download queue: progress, ETA, and open-folder actions for finished files."
            }
        }
    }

    pub fn tip_select_all(self) -> &'static str {
        match self {
            Self::Fr => "Coche tous les PDF de la liste pour les inclure dans le prochain téléchargement.",
            Self::En => "Check every PDF in the list so they are included in the next download.",
        }
    }

    pub fn tip_select_none(self) -> &'static str {
        match self {
            Self::Fr => "Décoche tous les PDF : aucun ne sera téléchargé tant que tu n’en resélectionnes pas.",
            Self::En => "Uncheck every PDF: nothing will download until you select some again.",
        }
    }

    pub fn tip_download_selection(self) -> &'static str {
        match self {
            Self::Fr => {
                "Enfile les PDF cochés vers le dossier de téléchargement (sous-dossier de la série), avec le parallélisme choisi."
            }
            Self::En => {
                "Queues the checked PDFs into the download folder (series subfolder), using the chosen parallelism."
            }
        }
    }

    pub fn tip_selection_count(self) -> &'static str {
        match self {
            Self::Fr => "Nombre de fichiers cochés par rapport au total listé sur ce topic.",
            Self::En => "How many files are checked versus the total listed on this topic.",
        }
    }

    pub fn tip_pdf_row(self) -> &'static str {
        match self {
            Self::Fr => "Clique la ligne ou la case pour inclure / exclure ce PDF du téléchargement.",
            Self::En => "Click the row or checkbox to include / exclude this PDF from the download.",
        }
    }

    pub fn tip_hide_list(self) -> &'static str {
        match self {
            Self::Fr => {
                "Masque toutes les lignes de cette liste — affichage seulement. Les téléchargements en cours continuent en arrière-plan et aucun fichier n’est supprimé du disque."
            }
            Self::En => {
                "Hides every row in this list — display only. Running downloads keep going in the background and no file is deleted from disk."
            }
        }
    }

    pub fn tip_clear_done(self) -> &'static str {
        match self {
            Self::Fr => {
                "Masque uniquement les téléchargements marqués « Terminé ». Les lignes en cours, en pause ou en échec restent affichées. Rien n’est effacé du disque."
            }
            Self::En => {
                "Hides only downloads marked “Done”. Running, paused or failed rows stay. Nothing is deleted from disk."
            }
        }
    }

    pub fn tip_stop(self) -> &'static str {
        match self {
            Self::Fr => {
                "Arrête ce téléchargement. Les octets déjà reçus sont conservés dans un fichier .part, tu peux reprendre plus tard."
            }
            Self::En => {
                "Stops this download. Bytes already received stay in a .part file so you can resume later."
            }
        }
    }

    pub fn tip_resume(self) -> &'static str {
        match self {
            Self::Fr => {
                "Reprend ce téléchargement là où il s’est arrêté (requête Range sur le fichier .part)."
            }
            Self::En => {
                "Resumes this download where it stopped (Range request against the .part file)."
            }
        }
    }

    pub fn tip_retry(self) -> &'static str {
        match self {
            Self::Fr => {
                "Relance ce téléchargement échoué. Reprend depuis le .part si des octets valides ont été reçus."
            }
            Self::En => {
                "Restarts this failed download. Resumes from the .part file if valid bytes were received."
            }
        }
    }

    pub fn tip_downloads_folder_label(self) -> &'static str {
        match self {
            Self::Fr => {
                "Ouvre le gestionnaire de fichiers sur le dossier de téléchargement configuré (celui du champ « Dossier de téléchargement »)."
            }
            Self::En => {
                "Opens the file manager on the configured download folder (the one set in the Download folder field)."
            }
        }
    }

    pub fn tip_cookie_status(self) -> &'static str {
        match self {
            Self::Fr => {
                "Indique qu’un cookie remixsid valide a été trouvé automatiquement dans un navigateur local (ou collé manuellement). Requis pour télécharger les PDF protégés par session VK."
            }
            Self::En => {
                "Shows that a valid remixsid cookie was found automatically in a local browser (or pasted manually). Required to download PDFs gated by a VK session."
            }
        }
    }

    pub fn tip_reload_cookies(self) -> &'static str {
        match self {
            Self::Fr => {
                "Relit remixsid depuis Brave/Chrome/Firefox via le coffre-fort système. Utile juste après une connexion à VK, ou si la coche verte manque au démarrage."
            }
            Self::En => {
                "Re-reads remixsid from Brave/Chrome/Firefox via the system keyring. Useful right after signing into VK, or if the green check is missing at startup."
            }
        }
    }

    pub fn tip_eta(self) -> &'static str {
        match self {
            Self::Fr => {
                "Estimation du temps restant : moyenne des durées des fichiers déjà terminés × fichiers restants, divisée par le nombre de téléchargements parallèles."
            }
            Self::En => {
                "Estimated time left: average duration of finished files × remaining files, divided by the parallel download count."
            }
        }
    }

    pub fn tip_open_folder(self) -> &'static str {
        match self {
            Self::Fr => {
                "Ouvre le gestionnaire de fichiers sur le dossier du PDF et pré-sélectionne le fichier (puis Entrée pour l’ouvrir)."
            }
            Self::En => {
                "Opens the file manager on the PDF’s folder and pre-selects the file (then press Enter to open it)."
            }
        }
    }

    pub fn tip_progress(self) -> &'static str {
        match self {
            Self::Fr => {
                "Progression du téléchargement. Orange (accent du thème) tant que c’est en cours ; vert à 100 % ; rouge en cas d’échec."
            }
            Self::En => {
                "Download progress. Theme accent while in progress; green at 100%; red on failure."
            }
        }
    }

    pub fn tip_status(self) -> &'static str {
        match self {
            Self::Fr => "Messages d’état de l’application (recherche, erreurs, confirmations).",
            Self::En => "Application status messages (search, errors, confirmations).",
        }
    }
}

/// Compact remaining-time label (`0:45`, `12:03`, `1h05m`).
fn format_eta(secs: u64) -> String {
    if secs >= 3600 {
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        format!("{h}h{m:02}m")
    } else {
        let m = secs / 60;
        let s = secs % 60;
        format!("{m}:{s:02}")
    }
}
