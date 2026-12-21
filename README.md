# ntfy-desktop-rs
A native Linux desktop app for [ntfy](https://ntfy.sh), written in Rust with [Slint](https://slint.dev).

It is a port of the [ntfy Android app](https://github.com/binwiederhier/ntfy-android) and works the same way: subscribe to
topics on ntfy.sh or your own server, get desktop notifications, read the message history and publish messages.

## Features
- Instant delivery from ntfy.sh or self-hosted servers (JSON stream or WebSockets)
- Desktop notifications with emojis, priorities, images, click URLs and action buttons
- Message history with search, Markdown and attachments
- Publishing with title, tags, priority, delay and attachments
- Users, custom headers and certificates (pinning and client certificates)
- Backup and restore, compatible with the Android app
- System tray icon and start on login
- `ntfy://` links and sharing files or text
- UnifiedPush distributor and a D-Bus API for scripts
- All translations of the Android app

## Install
Download the AppImage for your architecture (x86_64 or aarch64) from the
[releases](https://github.com/Bush-cat/ntfy-desktop-rs/releases), make it executable and run it:

```sh
chmod +x ntfy-desktop-rs-*.AppImage
./ntfy-desktop-rs-*.AppImage
```

On Arch Linux, build the package from [packaging/aur](packaging/aur/PKGBUILD):

```sh
cd packaging/aur && makepkg -si
```

Or build it from source (Rust 1.95+):

```sh
cargo build --release
./target/release/ntfy-desktop-rs
```

## Usage
```
ntfy-desktop-rs [OPTIONS] [URL]

  [URL]                 Subscribe to / open a topic (ntfy://host/topic or https://host/topic)
  -m, --minimized       Start hidden in the system tray
  --share-text <TEXT>   Open the share screen with text
  --share-file <FILE>   Open the share screen with a file
  --publish <TOPIC_URL> <MESSAGE>  Publish a message and exit
  --quit                Quit a running instance
```

Only one instance runs at a time. Starting it again brings the running window to the front.

Keyboard shortcuts: `Ctrl+N` subscribe, `Ctrl+R` refresh, `Ctrl+F` search, `Ctrl+,` settings, `Esc` back, `Ctrl+Q` quit.

### D-Bus
The app owns `ntfy.desktop.rs` on the session bus, with the object `/ntfy/desktop/rs` and the interface `ntfy.desktop.rs.App`:

- signal `MessageReceived(a{sv})`: sent for every received message if "Broadcast messages" is enabled in the settings.
  The keys are the same as in the Android app's `io.heckel.ntfy.MESSAGE_RECEIVED` broadcast.
- signal `UserAction(s intent, a{ss} extras)`: sent by "broadcast" action buttons
- method `SendMessage(a{sv})`: publishes a message (keys `base_url`, `topic`, `message`, `title`, `tags`, `priority`, `delay`)

```sh
busctl --user call ntfy.desktop.rs /ntfy/desktop/rs ntfy.desktop.rs.App SendMessage 'a{sv}' 2 topic s mytopic message s "Hi there"
```

## Data
- Database: `~/.local/share/ntfy/ntfy.db` (same format as the Android app)
- Settings: `~/.config/ntfy/settings.json`
- Attachments and icons: `~/.cache/ntfy/`

Set `NTFY_LOG=debug` to see debug output.

## Development
Run the tests with `cargo test`. The translations in `i18n/` come from the Android app; strings that only exist in the
desktop app are in `i18n/values/desktop.xml`.

Pushing a version tag builds the AppImages and creates a GitHub release with the commits since the previous tag:

```sh
git tag v0.2.0 && git push origin v0.2.0
```

To build an AppImage locally: `cargo build --release && packaging/appimage/build.sh`.

## Credits
[ntfy](https://github.com/binwiederhier/ntfy) was created by [Philipp C. Heckel](https://heckel.io). This app is based on the
[ntfy Android app](https://github.com/binwiederhier/ntfy-android) by Philipp C. Heckel and
[its contributors](https://github.com/binwiederhier/ntfy-android/graphs/contributors). Its design, features, backup format
and translations come from there. The translations are made by the ntfy community on
[Weblate](https://hosted.weblate.org/projects/ntfy/).

Thank you to these fantastic resources:
* [github/gemoji](https://github.com/github/gemoji) (MIT) as data source for an up-to-date [emoji.json](https://raw.githubusercontent.com/github/gemoji/master/db/emoji.json) file
* [Gotify](https://github.com/gotify/android) (MIT) for the original WebSocket connection logic
* [Roboto](https://github.com/googlefonts/roboto) (Apache 2.0) font, bundled
* [Slint](https://slint.dev) (Royalty-free license for desktop applications)

## License
Distributed under the [Apache License 2.0](LICENSE), like the ntfy Android app.
