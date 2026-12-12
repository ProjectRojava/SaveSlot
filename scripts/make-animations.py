#!/usr/bin/env python3
"""Bake the animated pixel-art SVGs (packaging/icons/saveslot-anim-*-{light,dark}-bg.svg) into frame
sheets the app can play (ADR-057).

GPUI cannot play an SVG's CSS animation (its SVG renderer ignores `@keyframes` and `var()`), so this
script plays it here instead. Every animation in these files uses `steps(1)`, so the picture only
changes at keyframe boundaries: the script collects those moments, draws the picture at each one,
merges consecutive identical pictures and writes

  * crates/saveslot-app/assets/anim/<name>-<light|dark>-<scale>.png: the distinct frames in a grid,
    drawn at twice the display scale so they stay sharp on high-density screens;
  * crates/saveslot-app/src/anim/frames.rs: each animation's size, frame grid and timeline.

The art is whole-pixel rectangles (`M x yhNv1h-Nz` paths, `shape-rendering="crispEdges"`), so it is
drawn exactly, one block of device pixels per art pixel; no SVG renderer is needed. The results are
committed: run this (Python 3 and Pillow) only after changing one of the SVGs.

Each animation has a timeline: an optional intro played once, then a loop. A "once" animation plays
its cycle once and then holds its still frame. The still frame is the picture under
`prefers-reduced-motion` (the files' own rule), shown when Reduce motion is on.
"""
import math
import os
import re
import sys
import xml.etree.ElementTree as ET

from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ICONS = os.path.join(ROOT, "packaging", "icons")
ASSETS = os.path.join(ROOT, "crates", "saveslot-app", "assets", "anim")
FRAMES_RS = os.path.join(ROOT, "crates", "saveslot-app", "src", "anim", "frames.rs")
SVG = "{http://www.w3.org/2000/svg}"
MAX_SHEET = 4096  # widest frame sheet, in pixels

# name: timeline (milliseconds) and display scales (device-independent pixels per art pixel).
#   loop: the cycle length, played forever (from 0, or from `intro`).
#   intro: played once before the loop.
#   once: the cycle length, played once; then the still frame stays.
ANIMATIONS = {
    "loading": dict(loop=1200, scales=[1, 2]),
    "connecting": dict(loop=2000, scales=[1, 2]),
    "empty": dict(loop=1200, scales=[2]),
    "error": dict(once=1600, scales=[1, 2]),
    "saving": dict(loop=1600, scales=[1]),
    "saved": dict(once=2400, scales=[1]),
    "syncing": dict(loop=1500, scales=[1]),
    # The wordmark spells out by 1.35 s and the prompt starts blinking at 1.9 s; after that the
    # slots (1.2 s) and the prompt (1 s) repeat together every 6 s.
    "splash": dict(intro=1900, loop=6000, scales=[4, 6]),
}


# --- CSS ---------------------------------------------------------------------------------------


def blocks(css):
    """Top-level `prelude{body}` pairs, with nested braces kept in the body."""
    out, i = [], 0
    while True:
        j = css.find("{", i)
        if j < 0:
            return out
        depth, k = 1, j + 1
        while depth:
            depth += {"{": 1, "}": -1}.get(css[k], 0)
            k += 1
        out.append((css[i:j].strip(), css[j + 1 : k - 1]))
        i = k


def decls(body):
    d = {}
    for part in body.split(";"):
        if ":" in part:
            k, v = part.split(":", 1)
            d[k.strip()] = v.replace("!important", "").strip()
    return d


def seconds(tok):
    m = re.fullmatch(r"(-?[\d.]+)(ms|s)", tok)
    if not m:
        return None
    v = float(m.group(1))
    return v / 1000 if m.group(2) == "ms" else v


def parse_animations(value):
    """`name dur steps(1) [delay] [infinite|n] [both|forwards|backwards]`, comma-separated."""
    out = []
    for one in value.split(","):
        a = dict(name=None, dur=None, delay=0.0, count=1.0, fill="none", steps=False)
        for tok in one.split():
            t = seconds(tok)
            if t is not None:
                if a["dur"] is None:
                    a["dur"] = t
                else:
                    a["delay"] = t
            elif tok == "steps(1)":
                a["steps"] = True
            elif tok == "infinite":
                a["count"] = math.inf
            elif tok in ("both", "forwards", "backwards", "none"):
                a["fill"] = tok
            elif re.fullmatch(r"[\d.]+", tok):
                a["count"] = float(tok)
            else:
                a["name"] = tok
        if not a["steps"] and a["dur"] > 0.05:
            sys.exit(f"only steps(1) animations can be baked: {one!r}")
        out.append(a)
    return out


def parse_transform(v):
    dx = dy = 0.0
    for fn, args in re.findall(r"(\w+)\(([^)]*)\)", v):
        nums = [float(x.strip().removesuffix("px") or 0) for x in args.split(",")]
        if fn == "translateX":
            dx += nums[0]
        elif fn == "translateY":
            dy += nums[0]
        elif fn == "translate":
            dx += nums[0]
            dy += nums[1] if len(nums) > 1 else 0
        else:
            sys.exit(f"unsupported transform {fn}")
    return (dx, dy)


def parse_style(css):
    rules, still_rules, keyframes = [], [], {}
    for prelude, body in blocks(css):
        if prelude.startswith("@keyframes"):
            frames = []
            for sel, kb in blocks(body):
                d = decls(kb)
                for off in sel.split(","):
                    off = off.strip()
                    pct = {"from": 0.0, "to": 100.0}.get(off)
                    frames.append((pct if pct is not None else float(off.rstrip("%")), d))
            keyframes[prelude.split()[1]] = sorted(frames, key=lambda f: f[0])
        elif prelude.startswith("@media"):
            if "prefers-reduced-motion" in prelude:
                for sel, rb in blocks(body):
                    still_rules.append((sel, decls(rb)))
            # prefers-color-scheme blocks only exist in the -auto files, which are not baked.
        elif not prelude.startswith(":root"):
            rules.append((prelude, decls(body)))
    return rules, still_rules, keyframes


def matches(selector, classes):
    return any(s.strip() == "*" or s.strip()[1:] in classes for s in selector.split(","))


# --- The picture ------------------------------------------------------------------------------


def rects(d):
    out = []
    for m in re.finditer(r"M(-?\d+) (-?\d+)h(-?\d+)v(-?\d+)h(-?\d+)z", d):
        x, y, w, h, back = map(int, m.groups())
        if back != -w:
            sys.exit(f"path is not a rectangle run: {m.group(0)}")
        out.append((x, y, w, h))
    if re.sub(r"M-?\d+ -?\d+h-?\d+v-?\d+h-?\d+z", "", d):
        sys.exit(f"unsupported path data: {d[:60]}")
    return out


def hex_rgb(c):
    c = c.lstrip("#")
    return tuple(int(c[i : i + 2], 16) for i in (0, 2, 4))


class Node:
    def __init__(self, el, rules, still_rules):
        self.classes = set(el.get("class", "").split())
        self.inline = decls(el.get("style", ""))
        self.fill = el.get("fill")
        self.rects = rects(el.get("d")) if el.tag == SVG + "path" else []
        self.children = [Node(c, rules, still_rules) for c in el if c.tag in (SVG + "g", SVG + "path")]
        d = {}
        for sel, rd in rules:
            if matches(sel, self.classes):
                d.update(rd)
        self.static = d
        self.anims = parse_animations(d["animation"]) if "animation" in d else []
        if "animation-delay" in self.inline:
            for a in self.anims:
                a["delay"] = seconds(self.inline["animation-delay"])
        s = {}
        for sel, rd in still_rules:
            if matches(sel, self.classes):
                s.update(rd)
        self.still = s


def base(node, still):
    d = dict(node.static)
    if still:
        d.update(node.still)
    op = float(d.get("opacity", 1))
    tr = parse_transform(d["transform"]) if "transform" in d else (0.0, 0.0)
    return op, tr


def value_at(kf, pct, prop, fallback):
    v = fallback
    for off, d in kf:
        if off <= pct + 1e-9 and prop in d:
            v = d[prop]
    return v


def state(node, t, keyframes, still):
    """(opacity, (dx, dy)) of a node at `t` seconds; `still` is the reduced-motion picture."""
    op, tr = base(node, still)
    if still:
        return op, tr
    for a in node.anims:
        kf = keyframes[a["name"]]
        local, dur = t - a["delay"], a["dur"]
        if local < 0:
            if a["fill"] not in ("backwards", "both"):
                continue
            pct = 0.0
        elif local >= a["count"] * dur:
            if a["fill"] not in ("forwards", "both"):
                continue
            pct = 100.0
        else:
            pct = (local % dur) / dur * 100
        o = value_at(kf, pct, "opacity", None)
        if o is not None:
            op = float(o)
        x = value_at(kf, pct, "transform", None)
        if x is not None:
            tr = parse_transform(x)
    return op, tr


def draw(root, t, keyframes, scale, size, still=False):
    w, h = size
    img = Image.new("RGBA", (w * scale, h * scale), (0, 0, 0, 0))

    def walk(node, alpha, dx, dy, fill):
        op, (tx, ty) = state(node, t, keyframes, still)
        alpha, dx, dy = alpha * op, dx + tx, dy + ty
        fill = node.fill or fill
        if alpha <= 0:
            return
        if node.rects and fill:
            r, g, b = hex_rgb(fill)
            layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
            for x, y, rw, rh in node.rects:
                x0, y0 = round((x + dx) * scale), round((y + dy) * scale)
                layer.paste((r, g, b, round(255 * alpha)), (x0, y0, x0 + rw * scale, y0 + rh * scale))
            img.alpha_composite(layer)
        for c in node.children:
            walk(c, alpha, dx, dy, fill)

    walk(root, 1.0, 0.0, 0.0, None)
    return img


def change_points(node, keyframes, end):
    """Every moment in [0, end) at which some animated property may change, in milliseconds."""
    pts = set()
    for a in node.anims:
        kf, dur, delay = keyframes[a["name"]], a["dur"], a["delay"]
        stop = delay + a["count"] * dur if a["count"] != math.inf else end
        k = math.floor(-delay / dur) if delay < 0 else 0
        for edge in (delay, stop):
            pts.add(edge)
        while delay + k * dur < min(stop, end):
            for off, _ in kf:
                pts.add(delay + k * dur + off / 100 * dur)
            k += 1
    for c in node.children:
        pts |= change_points(c, keyframes, end)
    return pts


# --- Baking -----------------------------------------------------------------------------------


def bake(name, cfg, variant):
    path = os.path.join(ICONS, f"saveslot-anim-{name}-{variant}-bg.svg")
    svg = ET.parse(path).getroot()
    vb = [int(float(v)) for v in svg.get("viewBox").split()]
    size = (vb[2], vb[3])
    style = svg.find(SVG + "style")
    rules, still_rules, keyframes = parse_style(style.text if style is not None else "")
    root = Node(svg, rules, still_rules)

    intro = cfg.get("intro", 0)
    span = intro + cfg.get("loop", 0) + cfg.get("once", 0)
    pts = sorted(
        {0}
        | {round(p * 1000) for p in change_points(root, keyframes, span / 1000) if 0 <= round(p * 1000) < span}
    )
    # Sample just after each change, so a value that changes at that moment is already new.
    timeline = []  # (start ms, picture bytes)
    for p in pts:
        sig = draw(root, (p + 0.5) / 1000, keyframes, 1, size).tobytes()
        if timeline and timeline[-1][1] == sig:
            continue
        timeline.append((p, sig))
    pictures, index = [], {}
    still_sig = draw(root, 0, keyframes, 1, size, still=True).tobytes()

    def frame_of(sig):
        if sig not in index:
            index[sig] = len(pictures)
            pictures.append(sig)
        return index[sig]

    steps = []  # (frame, start, end)
    for i, (start, sig) in enumerate(timeline):
        end = timeline[i + 1][0] if i + 1 < len(timeline) else span
        steps.append((frame_of(sig), start, end))
    still = frame_of(still_sig)

    def segment(lo, hi):
        out = []
        for f, s, e in steps:
            s, e = max(s, lo), min(e, hi)
            if e > s:
                if out and out[-1][0] == f:
                    out[-1] = (f, out[-1][1] + e - s)
                else:
                    out.append((f, e - s))
        return out

    if "once" in cfg:
        intro_steps, loop_steps = segment(0, span) + [(still, 0)], []
    else:
        intro_steps, loop_steps = segment(0, intro), segment(intro, span)

    # Sheets: every distinct picture, in a grid, per display scale (drawn at twice that).
    w, h = size
    sheets = []
    for scale in cfg["scales"]:
        px = scale * 2
        cols = max(1, min(len(pictures), MAX_SHEET // (w * px)))
        rows = math.ceil(len(pictures) / cols)
        sheet = Image.new("RGBA", (cols * w * px, rows * h * px), (0, 0, 0, 0))
        for i, sig in enumerate(pictures):
            pic = Image.frombytes("RGBA", size, sig).resize((w * px, h * px), Image.NEAREST)
            sheet.paste(pic, ((i % cols) * w * px, (i // cols) * h * px))
        theme = "dark" if variant == "dark" else "light"
        out = f"{name}-{theme}-{scale}.png"
        sheet.save(os.path.join(ASSETS, out), optimize=True)
        sheets.append((theme, scale, out, cols))
    return dict(size=size, intro=intro_steps, looped=loop_steps, still=still, sheets=sheets, count=len(pictures))


def main():
    os.makedirs(ASSETS, exist_ok=True)
    for f in os.listdir(ASSETS):
        if f.endswith(".png"):
            os.remove(os.path.join(ASSETS, f))
    lines = [
        "// Generated by scripts/make-animations.py from packaging/icons/saveslot-anim-*.svg; do not edit.",
        "// Regenerate after changing one of the SVGs (ADR-057).",
        "",
        "use super::{Sheet, Spec, Step};",
        "",
    ]
    for name, cfg in ANIMATIONS.items():
        light, dark = bake(name, cfg, "light"), bake(name, cfg, "dark")
        if (light["intro"], light["looped"], light["still"], light["count"]) != (
            dark["intro"], dark["looped"], dark["still"], dark["count"]
        ):
            sys.exit(f"{name}: the light and dark files do not animate alike")
        cols = {s[1]: s[3] for s in light["sheets"]}
        w, h = light["size"]
        const = name.upper()

        def steps(ss):
            return "&[" + ", ".join(f"Step({f}, {ms})" for f, ms in ss) + "]"

        sheets = ", ".join(
            f"Sheet {{ dark: {str(theme == 'dark').lower()}, scale: {scale}, cols: {cols[scale]}, "
            f'png: include_bytes!("../../assets/anim/{file}") }}'
            for theme, scale, file, _ in light["sheets"] + dark["sheets"]
        )
        lines += [
            f"pub(super) static {const}: Spec = Spec {{",
            f"    width: {w},",
            f"    height: {h},",
            f"    frames: {light['count']},",
            f"    still: {light['still']},",
            f"    intro: {steps(light['intro'])},",
            f"    looped: {steps(light['looped'])},",
            f"    sheets: &[{sheets}],",
            "};",
            "",
        ]
        print(f"{name}: {light['count']} frames, intro {len(light['intro'])} steps, loop {len(light['looped'])} steps")
    with open(FRAMES_RS, "w") as f:
        f.write("\n".join(lines))
    print("animations baked")


if __name__ == "__main__":
    main()
