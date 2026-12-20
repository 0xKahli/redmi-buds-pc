# Redmi Buds for PC

A small native app to control **Redmi Buds 6 Lite** earbuds from **Windows** or **Linux** instead of the Xiaomi Earbuds phone app.

- Battery level for each bud and the case (with charging indicator)
- Noise control: off / noise cancelling / transparency
- EQ presets and a 10-band custom EQ
- Find my buds (ring left, right or both)
- Tray icon with quick noise-control switching; closing the window keeps it in the tray
- Reconnects automatically
- Command line for scripts

It talks to the buds directly over Bluetooth (RFCOMM), so they only need to be paired with your computer as normal.

| | Windows | Linux |
|---|---|---|
| Code | [`src/`](src) | [`linux/`](linux) |
| Bluetooth | Windows Runtime APIs | BlueZ |
| Install | build the `.exe` | `./install.sh` |

Both versions share the same protocol code, [`src/protocol.rs`](src/protocol.rs).

## Windows

Requires Rust (stable, MSVC toolchain).

1. Build it: `cargo build --release`
2. Pair the buds in **Windows Settings → Bluetooth & devices**.
3. Run `target/release/redmibuds.exe`. It is a single file with no runtime or driver needed.

Command line (prints to the terminal you run it from):

```
redmibuds.exe status
redmibuds.exe anc off|noise|transparency
redmibuds.exe eq standard|voice|bass|treble|volume|balanced
```

## Linux

> **Only tested on Arch Linux** (with Hyprland). Other distros may work, but are untested.

On Arch:

```sh
sudo pacman -S --needed git rust base-devel
git clone https://github.com/0xKahli/redmi-buds-pc
cd redmi-buds-pc/linux
./install.sh
```

Pair and connect the buds, then open **Redmi Buds** from your launcher or run `redmibuds`.

```
redmibuds --tray
redmibuds status [--json]
redmibuds anc off|noise|transparency
redmibuds eq standard|voice|bass|treble|volume|balanced|custom
redmibuds find left|right|both|stop
```

See [linux/README.md](linux/README.md) for more.

## Compatibility

Tested with Redmi Buds 6 Lite (firmware 1.0.5.1), on Windows and on Arch Linux. The Linux version is new and has only been tested on Arch: connecting, status and noise control are tested, while changing the EQ and find my buds are not yet.

Other Redmi Buds models that use the same protocol (e.g. Buds 5 Pro, 6, 6 Pro, 6 Active) may work, since the app looks for any paired device whose name contains "Redmi Buds", but they are untested and some features may differ.

Firmware updates still require the official phone app.

**Find my buds is loud. Take the buds out of your ears first.**

## Credits and license

The Bluetooth protocol (message framing, authentication and commands) is ported from
[Gadgetbridge](https://codeberg.org/Freeyourgadget/Gadgetbridge)'s Redmi Buds support,
licensed under the GNU AGPL v3. This project is therefore also licensed under the
**GNU Affero General Public License v3.0 or later**; see [LICENSE](LICENSE).

Not affiliated with or endorsed by Xiaomi. Redmi is a trademark of Xiaomi.
