#!/usr/bin/env python3
"""Makes ui/cosmic/icons.slint from the icons of the COSMIC desktop.

  git clone https://github.com/pop-os/cosmic-icons
  git clone https://github.com/pop-os/cosmic-applets
  tools/cosmic-icons.py <folder with both>

Their symbolic icons are one colour: each becomes a component that draws the
same outlines in the colour it is given.
"""
import pathlib, re, sys
import xml.etree.ElementTree as ET

ICONS = {
    "ShutdownIcon": "system-shutdown-symbolic", "PrevIcon": "go-previous-symbolic", "NextIcon": "go-next-symbolic",
    "VolumeHighIcon": "audio-volume-high-symbolic", "VolumeMediumIcon": "audio-volume-medium-symbolic",
    "VolumeLowIcon": "audio-volume-low-symbolic", "VolumeMutedIcon": "audio-volume-muted-symbolic",
    "WiredIcon": "network-wired-symbolic", "OfflineIcon": "network-wired-disconnected-symbolic",
    "WifiFullIcon": "network-wireless-signal-excellent-symbolic", "WifiGoodIcon": "network-wireless-signal-good-symbolic",
    "WifiOkIcon": "network-wireless-signal-ok-symbolic", "WifiWeakIcon": "network-wireless-signal-weak-symbolic",
    "BellIcon": "cosmic-applet-notification-symbolic", "BellNewIcon": "cosmic-applet-notification-new-symbolic",
    "BellOffIcon": "cosmic-applet-notification-disabled-symbolic",
    "TilingOnIcon": "com.system76.CosmicAppletTiling.On", "TilingOffIcon": "com.system76.CosmicAppletTiling.Off",
    "SearchIcon": "system-search-symbolic", "ClearIcon": "edit-clear-symbolic", "HomeIcon": "user-home-symbolic",
    "OfficeIcon": "applications-office-symbolic", "SystemIcon": "applications-system-symbolic",
    "UtilitiesIcon": "applications-utilities-symbolic", "GraphicsIcon": "applications-graphics-symbolic",
    "GamesIcon": "applications-games-symbolic", "MultimediaIcon": "applications-multimedia-symbolic",
}
src = pathlib.Path(sys.argv[1])
found = {}
for repo in ("cosmic-icons", "cosmic-applets"):
    for f in (src / repo).rglob("*.svg"):
        found.setdefault(f.stem, f)
out = ["// Made by tools/cosmic-icons.py from the icons of the COSMIC desktop",
       "// (c) System76, CC BY-SA 4.0 (this file is under the same licence).", ""]
def num(v): return float(re.match(r"[-\d.]+", v).group())
def walk(e, box, opacity, out):
    tag = e.tag.split("}")[-1]
    if tag in ("defs", "clipPath", "mask"):
        return
    o = opacity * float(e.get("opacity", 1)) * float(e.get("fill-opacity", 1))
    if tag == "rect":
        x, y, w, h, r = (num(e.get(k, "0")) for k in ("x", "y", "width", "height", "rx"))
        d = f"M{x+r} {y}H{x+w-r}A{r} {r} 0 0 1 {x+w} {y+r}V{y+h-r}A{r} {r} 0 0 1 {x+w-r} {y+h}H{x+r}A{r} {r} 0 0 1 {x} {y+h-r}V{y+r}A{r} {r} 0 0 1 {x+r} {y}Z" if r else f"M{x} {y}H{x+w}V{y+h}H{x}Z"
    elif tag == "circle":
        x, y, r = (num(e.get(k, "0")) for k in ("cx", "cy", "r"))
        d = f"M{x-r} {y}A{r} {r} 0 1 0 {x+r} {y}A{r} {r} 0 1 0 {x-r} {y}Z"
    else:
        d = e.get("d") if tag == "path" else None
    if d and o > 0.02 and e.get("fill", "") != "none":
        rule = " fill-rule: evenodd;" if e.get("fill-rule") == "evenodd" else ""
        ink = "root.ink" if o > 0.99 else f"root.ink.with-alpha({o:.2f})"
        d = re.sub(r"\s+", " ", d)
        out.append(f'    Path {{ width: root.width; height: root.height; viewbox-width: {box[2]:g}; viewbox-height: {box[3]:g}; fill: {ink};{rule} commands: "{d}"; }}')
    for c in e:
        walk(c, box, o, out)
for name, icon in ICONS.items():
    f = found.get(icon) or sys.exit(f"no {icon}")
    root = ET.parse(f).getroot()
    box = [float(v) for v in root.get("viewBox", "0 0 16 16").split()]
    out += [f"export component {name} inherits Rectangle {{", "    in property <color> ink;", "    width: 16px;", "    height: 16px;"]
    walk(root, box, 1.0, out)
    out += ["}", ""]
pathlib.Path(__file__).parent.parent.joinpath("ui/cosmic/icons.slint").write_text("\n".join(out))
