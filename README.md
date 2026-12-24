<div align="center">

<img src="broskiIcon.png" alt="broski icon" width="96" />

# broski

A lightweight Linux browser built with WebKitGTK 6 and GTK 4. Designed to be invisible and smooth.

> Currently in heavy development

[Install](#install) · [Uninstall](#uninstall) · [Self-Build](#self-build) · [Features](#features) · [Roadmap](#roadmap)

</div>

---

## Install

Download the latest `broski-linux-x86_64.flatpak` bundle from the [GitHub Releases](https://github.com/akshdzn/broski/releases) page (or from the [Flatpak workflow](https://github.com/akshdzn/broski/actions/workflows/release.yml) artifacts), then install it with Flatpak:

```bash
flatpak install --user ./broski-linux-x86_64.flatpak
```

> Make sure the Flathub remote is configured so Flatpak can fetch the GNOME runtime automatically:
>
> ```bash
> flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
> ```

Launch the browser from your app launcher or via the terminal:

```bash
flatpak run io.github.akshdzn.broski
```

## Uninstall

To remove the Flatpak installation:

```bash
flatpak uninstall --user io.github.akshdzn.broski
```

To also remove saved app data (history, cookies, bookmarks, and settings):

```bash
flatpak uninstall --user --delete-data io.github.akshdzn.broski
```

If you built from source with Cargo, remove the cloned repository directory and any binary you copied into your `PATH`.

## Self-Build

First, clone the repository:

```bash
git clone https://github.com/akshdzn/broski.git
cd broski
```

### Prerequisites

- Rust toolchain with **Edition 2024** support
- **GTK 4** (`>= 4.20`) development headers
- **libadwaita** development headers
- **WebKitGTK 6.0** (`>= 2.52`) development headers

<details>
<summary>Install prerequisites (Debian/Ubuntu, Arch, Fedora)</summary>

**Debian / Ubuntu:**

```bash
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev
```

**Arch Linux:**

```bash
sudo pacman -S --needed base-devel pkgconf gtk4 libadwaita webkitgtk-6.0
```

**Fedora:**

```bash
sudo dnf install gcc pkgconf-pkg-config gtk4-devel libadwaita-devel webkitgtk6.0-devel
```

</details>

### Compile and Run

```bash
cargo build --release --locked
./target/release/broski
```

## Features

### Recently Completed

- [x] Set as default browser
- [x] In-app updater (testing)
- [x] Resolve logins (fix popups)
- [x] Memory saver
- [x] Adblock

### Basic Browser Functionality

- [x] Tab management (create, switch, close tabs; horizontal & vertical/compact sidebar layouts)
- [x] Navigation controls (back, forward, reload/stop, address bar)
- [x] URL normalization and configurable search engine
- [x] Address bar autocomplete (open tabs, history, and search suggestions)
- [x] Tab and history favicons with origin caching
- [x] Browsing history timeline, search, and clear history
- [x] Developer tools / inspector toggle
- [x] Core keyboard shortcuts (`Ctrl+T`, `Ctrl+R`, `Ctrl+B`, `Alt+Left/Right`, `Escape`)
- [x] File downloads manager (progress, open downloaded folder) (Barebones)
- [x] Page zoom controls (`Ctrl++`, `Ctrl+-`, `Ctrl+0`) + scroll wheel
- [x] Fullscreen support (`F11` and HTML5 video fullscreen)
- [x] Cookie & site data management (inspect and clear per-site storage)
- [x] Security / HTTPS certificate status indicator in the address bar
- [x] Find in page (`Ctrl+F` with match count and next/previous navigation)
- [x] Print & save page as PDF (`Ctrl+P`)
- [x] Private / incognito browsing mode (ephemeral session, no history recording)
- [x] Session restore & reopen closed tab (`Ctrl+Shift+T`, restore tabs on startup)
- [x] Site permissions prompts (camera, microphone, geolocation, notifications)
- [x] Custom context menu actions (open in new tab, copy link, save image, inspect)
- [x] Bookmarks / favorites (save, quick-access bar or panel)

## Roadmap

- [ ] Custom download manager
- [ ] Custom start screen
- [ ] Profiles
- [ ] Folders
- [ ] Pinned tabs
