# Redmi Buds for Windows

A small native Windows app to control **Redmi Buds 6 Lite** earbuds from your PC instead of the Xiaomi Earbuds phone app.

- Battery level for each bud and the case (with charging indicator)
- Noise control: off / noise cancelling / transparency
- EQ presets and a 10-band custom EQ
- Find my buds (ring left, right or both)
- Tray icon with quick noise-control switching; closing the window keeps it in the tray
- Reconnects automatically; sharp on high-DPI displays
- Single ~5 MB executable, no runtime or driver needed

It talks to the buds directly over Bluetooth (RFCOMM) using the Windows Runtime APIs, so the buds just need to be paired with Windows as normal.

**On Linux?** See [linux/](linux/README.md) for the Linux version.

## Usage

1. Pair the buds in **Windows Settings → Bluetooth & devices**.
2. Run `redmibuds.exe`.

Command line (prints to the terminal you run it from):

```
redmibuds.exe status
redmibuds.exe anc off|noise|transparency
redmibuds.exe eq standard|voice|bass|treble|volume|balanced
```

## Building

Requires Rust (stable, MSVC toolchain) on Windows.

```
cargo build --release
```

The executable is written to `target/release/redmibuds.exe`.

## Compatibility

Tested with Redmi Buds 6 Lite (firmware 1.0.5.1). Other Redmi Buds models that use the same protocol (e.g. Buds 5 Pro, 6, 6 Pro, 6 Active) may work, since the app connects to any paired device whose name contains "Redmi Buds", but they are untested and some features may differ.

Firmware updates still require the official phone app.

## Credits and license

The Bluetooth protocol (message framing, authentication and commands) is ported from
[Gadgetbridge](https://codeberg.org/Freeyourgadget/Gadgetbridge)'s Redmi Buds support,
licensed under the GNU AGPL v3. This project is therefore also licensed under the
**GNU Affero General Public License v3.0 or later**; see [LICENSE](LICENSE).

Not affiliated with or endorsed by Xiaomi. Redmi is a trademark of Xiaomi.
