# VK PDF Downloader

A **native GTK4 / libadwaita** app for [Omarchy](https://omarchy.org/) (Arch Linux): search a VK discussion board for comic series, pick PDFs, and download them in parallel — with a progress UI and an Omarchy desktop launcher.

> **⚡ Built for Omarchy:** first launch already suggests the public board *Au Phil Des Bulles* (`203785966`) and the query `tintin`, so you can try the full flow in one click.

```
VK board topic  →  PDF list  →  parallel downloads under ./download/<series>/
```

---

### ☕ Support the Project
If this saves you an evening of hunting Tintin (or Schtroumpfs) topics by hand, a tip is always appreciated.

[![Donate via PayPal](https://img.shields.io/badge/Donate-PayPal-blue.svg?style=for-the-badge&logo=paypal)](https://paypal.me/austraz)

---

### 💬 Feedback & Community
Got a question, found a bug, or have a suggestion? Open an [**issue**](https://github.com/austrasien/vk-pdf-dl/issues).

---

## 🚀 Overview

VK boards like *Au Phil Des Bulles* host thousands of comic topics. This app searches the board (web engines first, then a progressive board crawl), opens a topic, lists attached PDFs, and downloads the ones you select — with stop / resume / retry per file.

**Why bother?**

| | Without ❌ | With VK PDF Downloader ✅ |
| :--- | :--- | :--- |
| **Find a series** | Manual scroll / browser search | Board ID + keyword (e.g. `tintin`) |
| **Grab many PDFs** | One-by-one in the browser | Multi-select + parallel downloads |
| **Session-gated files** | Login wall / broken CDN links | Auto `remixsid` from your local browser |
| **Omarchy** | — | Desktop entry via `./install-desktop.sh` |

> **Note:** Downloads go to a local `./download/` folder (or the path you choose). Preferences live under `~/.config/vk-pdf-dl/` and are never committed to git.

## ✨ Key Features

### 🔎 Search, pause, resume
- Search via Bing / Brave / Google, with a full VK board scan as fallback.
- Progressive series list while the board is scanned; **Stop** → **Resume search** continues at the same page.
- Hide the Series panel until at least one hit appears.

### 📥 Downloads that survive hiccups
- Parallel downloads (slider), `.part` resume, per-row Stop / Resume / Retry.
- “Open download folder” from the Downloads screen.
- ETA based on finished files × remaining work.

### 🍪 Local VK session (your machine only)
- Reads `remixsid` from Brave / Chrome / Chromium / Firefox when you are already logged into VK.
- Uses the system keyring (`secret-tool`) to decrypt Chromium cookies — nothing is sent to a third-party server.
- Manual paste or `VK_PDF_DL_COOKIES` still work; cache file is `~/.config/vk-pdf-dl/vk-cookies.txt`.

### 🧩 Omarchy-friendly
- FR / EN UI with detailed tooltips.
- Accent color follows Omarchy theme when available.
- `./install-desktop.sh` installs `org.omarchy.VkPdfDl.desktop` (direct binary exec, no `bash -lc`, so D-Bus / keyring stay available).

## 🛠 Installation (Omarchy)

1. **Packages:**

   ```sh
   sudo pacman -S --needed gtk4 libadwaita pkgconf base-devel rust
   ```

2. **Clone, build, install launcher:**

   ```sh
   git clone https://github.com/austrasien/vk-pdf-dl.git
   cd vk-pdf-dl
   cargo build --release
   ./install-desktop.sh
   ```

3. **Run** from the app menu (*VK PDF Downloader*) or:

   ```sh
   ./target/release/vk-pdf-dl
   ```

Optional: `./target/release/vk-pdf-dl --diagnose-cookies` (prints lengths / OK-FAIL only — never cookie values).

## ⚖️ License

Licensed under the **MIT License**. Permissive for both personal and commercial use, provided attribution is maintained.

---
*Developed so VK board comics are searchable and downloadable on Omarchy — without babysitting the browser.*
