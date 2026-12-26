# Lys

A fast, lightweight web browser for Windows and Linux, with a native interface and a built-in ad blocker.

- Vertical or horizontal tabs, spaces, and favorites that can be imported from other browsers
- Separate accounts, favorites and lock for each space
- Several windows, and private windows that leave no history or cookies behind
- Idle tabs go to sleep to free memory
- Ads and trackers blocked with EasyList and EasyPrivacy
- Optional account that syncs computers, with end-to-end encryption. Saved passwords never leave the computer
- No ads of its own. Computers are only counted if their user accepts, without any identifier
- Available in 13 languages

Lys is written in Rust. The interface is drawn with Direct2D, pages are displayed by
[WebView2](https://developer.microsoft.com/microsoft-edge/webview2/) and filtered by
[adblock-rust](https://github.com/brave/adblock-rust). On Linux, the interface is drawn with Cairo and pages are displayed
by Chromium, through [CEF](https://github.com/chromiumembedded/cef).

## Build

You need Windows 10 or 11, the WebView2 runtime (included in Windows 11), [Rust](https://rustup.rs) and the Visual Studio
C++ build tools.

```
cargo run
cargo test --workspace
cargo build --release
```

The release build is written to `target/release/lys.exe`. The installer carries it inside, so it is built next, with
`LYS_EXE` set to that file:

```
$env:LYS_EXE = "$PWD\target\release\lys.exe"
cargo build --release -p lys-setup
```

It is written to `target/release/lys-setup.exe`. It installs Lys for the current Windows user, without administrator
rights, and also repairs, updates and removes it. A copy installed this way looks for new versions once a day: each
release has an `update.json` that gives the version and the hash of its installer, signed by the publisher.

Data is stored in `%LOCALAPPDATA%\Lys`. Use a separate profile while developing:

```
cargo run -- --profile C:\path\to\test-profile
```

`--quit` closes all windows of the running copy. They open again at the next start. `--new-window` and `--private-window`
open a window in the running copy.

## Linux

The Linux version is a workspace of its own, in `linux/`. It shares the pages, languages, legal texts and logo of the
Windows version. It needs X11, or XWayland on Wayland, and a 64-bit Intel or AMD processor. The packages for
Debian and Ubuntu, Fedora and Arch are in the releases. Lys looks for a new version once a day, checks its signature and
asks for the password of an administrator to install it.

```
cd linux
cargo test --release
package/build.sh
```

`package/build.sh` runs on Debian or Ubuntu and makes the three packages. The first build downloads CEF. This version
cannot play H.264 videos, which need a license that the public builds of CEF do not have. Data is stored in
`~/.local/share/lys`.

## Project layout

| Path | Contents |
| --- | --- |
| `src/window.rs` | Windows, input and system dialogs |
| `src/app.rs` | State and events of a window |
| `src/app/` | Tabs, folders, split views, actions, favorites and downloads, app pages, popups, site permissions, spaces, panels, keyboard, layout and painting |
| `src/engine.rs` | Everything that talks to WebView2 |
| `src/blocker.rs` | Ad and tracker blocking |
| `src/store.rs` | Saved data |
| `src/account.rs`, `src/sync.rs`, `src/crypto.rs` | Account, sync between computers and encryption |
| `src/passwords.rs` | Passwords imported from a CSV file |
| `src/extensions.rs` | Extensions taken from other browsers |
| `src/shortcuts.rs` | Keyboard shortcuts and their changes |
| `src/taskbar.rs` | Menu of the taskbar button |
| `src/import.rs`, `src/sqlite.rs` | Import from other browsers |
| `src/draw.rs`, `src/colors.rs`, `src/motion.rs` | Drawing helpers, theme and animations |
| `src/accessibility.rs` | Screen readers and contrast themes |
| `src/feeds.rs` | RSS and GitHub feeds of live folders |
| `src/i18n.rs` | Translations |
| `src/updates.rs` | New versions of an installed copy, checked with a signature |
| `setup/` | Installer and uninstaller, with their own translations |
| `pages/` | HTML, CSS and JavaScript of the app pages, and the scripts added to websites |
| `linux/` | Linux version, with its own packages |
| `server/` | Server of the accounts, with its own README |
| `locales/` | One file per language |
| `legal/` | Privacy policy, terms and third-party licenses |
| `assets/` | Logo, icons, and the public key that checks new versions |

## Contributing

- Run `cargo fmt` and `cargo test` before sending a change.
- Every language file must have the same keys. A test checks it.
- When a dependency changes, update `legal/licenses.json`. A test checks the versions.

## License

[GPL-3.0-or-later](LICENSE). Parts made by others keep their own license, listed in `legal/licenses.json`.
