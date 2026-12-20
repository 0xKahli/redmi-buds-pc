# Redmi Buds for Linux

A small native app to control **Redmi Buds 6 Lite** earbuds from Linux. It is the
Linux version of the [Windows app](../README.md) and shares its protocol code.

- Battery level for each bud and the case
- Noise control: off / noise cancelling / transparency
- EQ presets and a 10-band custom EQ
- Find my buds
- Tray icon with quick noise-control switching; closing the window keeps it in the tray
- Command line and D-Bus interface, for scripts and bar widgets

> **Only tested on Arch Linux** (with Hyprland). Other distros may work, but are untested.

## Install (Arch)

```sh
sudo pacman -S --needed git rust base-devel
git clone https://github.com/0xKahli/redmi-buds-pc
cd redmi-buds-pc/linux
./install.sh
```

This installs to `~/.local`, without root. `./install.sh --uninstall` removes it.

## Use

Pair and connect the buds as usual first. The app never connects them by itself,
so it won't pull them away from your phone.

```
redmibuds                 open the window (and tray icon)
redmibuds --tray          start in the tray only
redmibuds status [--json]
redmibuds anc off|noise|transparency
redmibuds eq standard|voice|bass|treble|volume|balanced|custom
redmibuds find left|right|both|stop
```

If your desktop has no tray, closing the window quits the app.

**Find my buds rings loudly. Take them out of your ears first.**

## How it works

It looks up the paired buds through BlueZ, asks them over SDP for their control
channel, and talks to them over an RFCOMM socket. It needs no root and no
background service.

## Compatibility

Tested with Redmi Buds 6 Lite (firmware 1.0.5.1) on Arch Linux with Hyprland only.
Other Redmi Buds that use the same protocol may work, but are untested.

## Credits and license

The protocol is ported from
[Gadgetbridge](https://codeberg.org/Freeyourgadget/Gadgetbridge), licensed under
the GNU AGPL v3, so this project is licensed under the **GNU AGPL v3.0 or later**;
see [LICENSE](../LICENSE).

Not affiliated with or endorsed by Xiaomi.
