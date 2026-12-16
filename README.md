# appimaged-rs

A tiny Rust replacement for `appimaged`: it puts your AppImages in your app launcher.

Started as an experiment after finding that [go-appimage](https://github.com/probonopd/go-appimage)'s `appimaged` sleeps for one
second for every menu entry it writes, and by default rewrites all of them at each start.

## What it does

- Scans `~/Applications`, `~/Downloads` and `~/.local/bin` (configurable) in parallel
- Writes a `.desktop` entry and icon for each AppImage, and makes it executable
- Skips AppImages that have not changed
- Watches those folders and adds or removes entries as files come and go
- Reads metadata with `unsquashfs`, without ever running the AppImage

## Configuration

`~/.config/appimaged-rs/config.toml` (or under `$XDG_CONFIG_HOME`) is created on first run:

```toml
watch = [
    "~/Applications",
    "~/Downloads",
    "~/.local/bin",
]
```

Subfolders are not watched. `~` and relative paths refer to your home folder. Restart after editing.
Removing a folder from the list keeps the menu entries already made for its AppImages.

## Not supported

Updates, thumbnails, type 1 AppImages, removable drives. AppImages that don't use
SquashFS get a generic entry.

## Install

Needs `unsquashfs` (squashfs-tools). `notify-send` is optional.

```sh
cargo install --path .
appimaged-rs            # run as a daemon
appimaged-rs --once     # scan and exit
```

## License

[MIT](LICENSE)
