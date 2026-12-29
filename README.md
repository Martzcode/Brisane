<div align="center">

# Brisane

**A lightweight, security-focused web browser written in Rust.**

Powered by the [Servo](https://servo.org/) engine and [egui](https://github.com/emilk/egui), for Windows, macOS and Linux.

[![CI](https://github.com/Martzcode/Brisane/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Martzcode/Brisane/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/Martzcode/Brisane)](https://github.com/Martzcode/Brisane/releases/latest)
[![License](https://img.shields.io/github/license/Martzcode/Brisane)](LICENSE)

[Download](#installation) · [Features](#features) · [Roadmap](#roadmap) · [Contributing](#contributing)

</div>

> [!WARNING]
> Brisane is in early development. It is great for experimenting, but it is not ready to be your everyday browser, nor to handle sensitive accounts.

## Why Brisane?

- **Safe by default.** Web content is untrusted. Pages can only navigate to `http` and `https` addresses, and no security protection is turned off for convenience.
- **Light.** Few dependencies, no bundled Chromium, and every addition is weighed against startup time and binary size.
- **Built to last.** The engine and the interface sit behind the project's own traits, so either one can be replaced without rewriting the browser.

## Features

- One process for each site: a page that crashes does not take the others down
- Sandboxed pages on Windows and Linux: no access to your files, the network, other programs or the other sites
- Clear warnings for unencrypted pages and invalid certificates
- Tabs, with the usual shortcuts and protection against unwanted popups
- Page rendering with Servo, a modern engine written in Rust
- Mouse, wheel and keyboard input, including international keyboard layouts
- Address bar that also searches the web, with the search engine of your choice, back, forward and reload
- Favorites and history, with a search and suggestions in the address bar. They never leave your computer, and are encrypted on Windows
- Text fields, drop-down lists and native cursors
- Full context menu: save pages, links and images, take screenshots, view the source, search the web for the selected text
- Downloads without size limit, which never replace nor open a file, and sending files to sites
- Search in the page, ignoring case and accents
- Full screen with F11, or from a page, which can always be left with Esc
- Private windows, which keep nothing on disk
- Page messages (`alert`, `confirm`, `prompt`) that cannot be mistaken for the browser's own
- Settings: search engine, start page, light or dark theme, default zoom, downloads folder
- Disk cache, for faster repeat visits
- Stays signed in to sites, with encrypted cookies (Windows only for now)
- Copy, cut and paste (pasting is not available on Linux yet)
- HiDPI screens

## Installation

Download the file for your system from the [latest release](https://github.com/Martzcode/Brisane/releases/latest).

| System | File | How to install |
| --- | --- | --- |
| Windows (x64) | `.exe` | Portable, run it directly |
| Windows (x64) | `.msix` | Trust the `.cer` certificate from the same release, then open the package |
| Debian, Ubuntu (x64) | `.deb` | `sudo apt install ./brisane_*_amd64.deb` |
| Fedora, openSUSE (x64) | `.rpm` | `sudo dnf install ./brisane-*.x86_64.rpm` or `sudo zypper install ./brisane-*.x86_64.rpm` |

macOS packages are paused for now. You can still [build Brisane from source](#building-from-source) on a Mac.

## Command line

```sh
brisane [--private] [URL]
```

## Roadmap

- [x] Sandboxing of web content on Windows and Linux
- [ ] Sandboxing of web content on macOS

Ideas and bug reports are welcome in the [issues](https://github.com/Martzcode/Brisane/issues).

## Building from source

You need Rust 1.95 or newer and the usual native build tools (a C/C++ compiler, CMake and Python 3). The first build compiles Servo and takes a while.

```sh
git clone https://github.com/Martzcode/Brisane.git
cd Brisane
cargo run --release
```

On Debian and Ubuntu, this script installs the required system packages:

```sh
bash .github/scripts/install-linux-deps.sh
```

## Architecture

The core never depends on Servo or egui directly. Only the adapters do.

| Path | Role |
| --- | --- |
| [`src/engine`](src/engine) | `WebEngine` trait, page state and input types |
| [`src/engine/servo_adapter.rs`](src/engine/servo_adapter.rs) | Servo implementation of the engine |
| [`src/ui`](src/ui) | `BrowserUi` trait and address handling |
| [`src/ui/egui_adapter.rs`](src/ui/egui_adapter.rs) | egui implementation of the interface |
| [`tests`](tests) | Integration tests against a real Servo instance |

## Contributing

Contributions are welcome. For anything significant, please open an issue first to discuss it. Before submitting a pull request, run:

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

Every pull request is checked on Linux and Windows. The project conventions are described in [agent.md](agent.md) (in French).

## License

Brisane is distributed under the [Apache License 2.0](LICENSE).
