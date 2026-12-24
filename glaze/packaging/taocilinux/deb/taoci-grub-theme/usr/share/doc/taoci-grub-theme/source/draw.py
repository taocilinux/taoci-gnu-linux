#!/usr/bin/env python3
"""Draw the Taoci GRUB theme: pictures, icons, probe fonts, theme files and taoci.cfg.

    draw.py [size ...]      run from a checkout of taoci-gnu-linux, then fonts.sh

Writes ../../../grub/themes/taoci/. Needs numpy, scipy, pillow and rsvg-convert.
The menu is a slab of celadon with the two characters of Taoci carved under the glaze. The selected entry is
glaze running out of the slab, the countdown is a thinner run along a groove.
"""
import io, re, struct, subprocess, sys
from pathlib import Path
import numpy as np
from PIL import Image
from scipy import ndimage as nd
from scipy.spatial import cKDTree
import icons

HERE = Path(__file__).resolve().parent
REPO = next(p for p in HERE.parents if (p / 'brand/taoci').is_dir())
OUT = HERE.parents[2] / 'grub/themes/taoci'
OUTER, INNER, WORD, HANZI = re.findall(r'\sd="([^"]*)"', (REPO / 'brand/taoci/taoci-brush-lockup-full-on-dark.svg').read_text())[:4]
CHAR, CREAM, RED = '#1F1E1C', '#FAF9F5', '#D33A26'
CELADON, INK, TEXT, QUIET, GROOVE = '#83C5AE', '#06120F', '#EDE7DA', '#A39B8E', '#4A4640'
WORDMARK = f'<path fill="{RED}" d="{OUTER}"/><path fill="{CREAM}" d="{INNER}"/><path fill="{CREAM}" d="{WORD}"/>'
# menu font px: (small font px, terminal font px, height the slab is drawn at, smallest screen height)
SIZES = {19: (15, 14, 720, 0), 22: (17, 17, 864, 840), 26: (20, 20, 1080, 1065),
         34: (26, 25, 1440, 1320), 43: (33, 33, 1800, 1720), 52: (40, 40, 2160, 2060)}
SLABS = {'wide': 700, 'mid': 540, 'narrow': 300}     # where the dip line is, at size 26
RUN, BAR = 1095, 30                                  # length of the selected run, room for the scroll bar
hexc = lambda c: np.array([int(c[i:i + 2], 16) for i in (1, 3, 5)]) / 255

def svg(body, box, w, h):
    doc = f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="{" ".join(map(str, box))}">{body}</svg>'
    png = subprocess.run(['rsvg-convert', '-w', str(w), '-h', str(h)], input=doc.encode(), stdout=subprocess.PIPE, check=True).stdout
    return np.asarray(Image.open(io.BytesIO(png)).convert('RGBA')).astype(float) / 255

def noise(shape, cell, seed):
    """Smooth value noise, -1..1, cell = feature size in pixels."""
    g = np.random.default_rng(seed).uniform(-1, 1, (64, 64))
    y, x = np.mgrid[0:shape[0], 0:shape[1]]
    return nd.map_coordinates(g, [y / cell[0] + 1, x / cell[1] + 1], order=3, mode='wrap')

def step(a, b, x):
    t = np.clip((x - a) / (b - a), 0, 1); return t * t * (3 - 2 * t)

def save(a, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    Image.fromarray(np.clip(np.round(a * 255), 0, 255).astype(np.uint8)).save(path, optimize=True)

# Glaze: colour by absorption, so it gets greener where it is thicker
BODY, K = np.array([0xE8, 0xF0, 0xDF]) / 255, np.array([.571, .197, .248])
def glaze(t, spec=0.): return np.clip(BODY * np.exp(-K * t[..., None]) + np.asarray(spec)[..., None], 0, 1)

def rim(d, a, t0=0.):
    """Glaze and coverage at distance d inside an edge: thin at the rim, a pooled roll, then level."""
    gy, gx = np.gradient(nd.gaussian_filter(d, 1.2 * a)); n = np.hypot(gy, gx) + 1e-6
    u = d / a
    t = 1 + .55 * np.exp(-((u - 11) / 7) ** 2) - .85 * np.exp(-np.clip(u, 0, None) / 2.6)
    shine = .34 * np.clip((gy * .85 + gx * .5) / n, 0, 1) * np.exp(-((u - 5.5) / 2.4) ** 2)
    return glaze(t + t0, shine), np.clip(d + .5, 0, 1)

def slab(e0, a, h):
    """The dipped slab, left edge of the screen to a little past the dip line."""
    e = e0 * a; w = round(e + 24 * a)
    y, x = np.mgrid[0:h, 0:w].astype(float); v = y / h * 1080
    loose = np.maximum(step(190, 60, v), step(920, 1040, v))    # straight where the menu rows meet it
    d = e + loose * a * (11 * noise((h, w), (h / 9.8, 4000 * a), 31) + 4 * noise((h, w), (h / 29, 4000 * a), 32)) - x
    far = step(560 / 700 * e, 330 / 700 * e, x)
    t0 = far * (.20 * noise((h, w), (420 * a, 520 * a), 3) + .10 * noise((h, w), (120 * a, 160 * a), 5))
    pts = np.random.default_rng(9).uniform([-60 * a, -60 * a], [h + 60 * a, e + 200 * a], (round(260 * (e0 + 260) / 960), 2))
    wy, wx = (c + 9 * a * noise((h, w), (60 * a, 60 * a), s) for c, s in ((y, 21), (x, 22)))
    q, _ = cKDTree(pts).query(np.stack([wy.ravel(), wx.ravel()], 1), k=2); f = (q[:, 1] - q[:, 0]).reshape(h, w)
    gy, gx = np.gradient(f)
    crackle = np.exp(-(f / np.maximum(np.hypot(gy, gx), .25) / (.8 * max(a, 1))) ** 2)
    t0 = (t0 + .22 * crackle * step(e - 24 * a, e - 70 * a, x)) * np.clip(d / (30 * a), 0, 1)
    rgb, al = rim(d, a, t0); al = al[..., None]
    return rgb * al + hexc(CHAR) * (1 - al)

def carved(a, height, gap):
    """The two characters, one above the other, cut into the slab. Clear outside the cuts."""
    subs = re.findall(r'M[^M]*', HANZI); left = lambda d: float(re.match(r'M\s*(-?[\d.]+)', d).group(1)) < 865
    parts = [(''.join(d for d in subs if left(d)), (740, 19, 123, 161)), (''.join(d for d in subs if not left(d)), (866, 19, 119, 161))]
    ch, pad = round(height * a), round(8 * a); w = round(ch * 123 / 161) + 2 * pad
    m = np.zeros((2 * ch + round(gap * a) + 2 * pad, w)); y = pad
    for d, box in parts:
        cw = round(ch * box[2] / box[3]); x = (w - cw) // 2
        m[y:y + ch, x:x + cw] = svg(f'<path fill="#fff" d="{d}"/>', box, cw, ch)[..., 3]; y += ch + round(gap * a)
    dc = nd.gaussian_filter(nd.distance_transform_edt(m > .5), 1.0 * a) * (nd.gaussian_filter(m, a) > .02)
    cut = 1 - np.exp(-dc / (13 * a)); cut = .62 * cut + .38 * nd.shift(cut, (5 * a, 4 * a), order=1)
    gy, gx = np.gradient(nd.gaussian_filter(dc, 1.4 * a))
    light = .10 * np.exp(-((dc / a - 4) / 3) ** 2) * (dc > .3 * a) * np.clip(-(gy * .8 + gx * .6), -1, 1)
    t = 1.55 * cut
    return np.dstack([glaze(1 + t, light), np.clip(t / .16, 0, 1)])

def smooth_union(p, q, k):
    h = np.clip(.5 + .5 * (p - q) / k, 0, 1); return q * (1 - h) + p * h + k * h * (1 - h)

def rrect(x, y, x0, y0, x1, y1, r):
    """Distance inside a rounded rectangle."""
    qx = np.maximum(x0 + r - x, x - (x1 - 1 - r)); qy = np.maximum(y0 + r - y, y - (y1 - 1 - r))
    return r - np.hypot(np.maximum(qx, 0), np.maximum(qy, 0)) - np.minimum(np.maximum(qx, qy), 0)

def run(a, half, length, pad, k, hole=None):
    """A run leaving the dip line: the first 60 px lie on the slab. hole cuts a pane out of it."""
    h, w = round(2 * (half + pad) * a), round(length * a); y, x = np.mgrid[0:h, 0:w].astype(float)
    r = rrect(x, y, -400 * a, pad * a, w - 6 * a, h - pad * a, min(half, 31) * a)
    d = smooth_union(60 * a - x, r, k * a); d = np.where(x < 20 * a, np.maximum(d, 40 * a), d)
    if hole is None: return np.dstack(rim(d, a))
    t, l, rad = hole
    cut = -rrect(x, y, l * a, (pad + t) * a, w - (6 + t) * a, h - (pad + t) * a, rad * a)
    rgb, al = rim(np.minimum(d, cut), a); al = al[..., None]
    pane = (cut < d)[..., None]
    return np.dstack([np.where(pane, rgb * al + hexc(CHAR) * (1 - al), rgb), np.where(pane, 1, al)[..., 0]])

def nine(p, name, l, r, t, b, tall=False):
    """Cut a picture into the nine pieces GRUB builds a box from. tall: the box is higher than the picture."""
    h, w = p.shape[:2]; xs, ys = (0, l, w - r, w), (0, t, h - b, h)
    for j, row in enumerate(('nw n ne', 'w c e', 'sw s se')):
        for i, k in enumerate(row.split()):
            q = p[ys[j]:ys[j + 1], xs[i]:xs[i + 1]]
            if k in 'nsc': q = q[:, :4]              # the same all along, GRUB stretches it
            if tall and k in 'wec': q = q[:4]
            save(q, Path(f'{name}_{k}.png'))

def theme(px, name, d):
    small, term, h, _ = SIZES[px]; a = px / 26; n = lambda v: round(v * a)
    e = n(SLABS[name]); left = e - n(60); text = left + n(200)
    rows = 24 * (int(term * 1.32) + 1) + 2 * n(4)      # GRUB moves a box that is under 80 x 24 letters
    kind = 'small' if name == 'narrow' else 'large'
    cw, ch = Image.open(d / f'carved-{kind}.png').size
    (d / f'{name}.txt').write_text(f'''# Written by draw.py. GRUB paints the last component first.
desktop-color: "{CHAR}"
title-text: ""
terminal-font: "Taoci Mono Regular {term}"
terminal-box: "pane_*.png"
terminal-border: "{n(4)}"
terminal-left: "{left + n(98)}"
terminal-top: "21%"
terminal-width: "{n(RUN + 45) - n(98) - n(44)}"
terminal-height: "{rows}"
+ boot_menu {{
  left = {left}
  top = 28%
  width = {n(RUN + BAR)}
  height = 53%
  item_font = "Taoci Menu Regular {px}"
  item_color = "{TEXT}"
  selected_item_color = "{INK}"
  item_height = {n(56)}
  item_spacing = {n(16)}
  item_padding = 0
  icon_width = {n(40)}
  icon_height = {n(40)}
  item_icon_space = {n(20)}
  item_pixmap_style = "item_*.png"
  selected_item_pixmap_style = "select_*.png"
  scrollbar = true
  scrollbar_slice = "center"
  scrollbar_width = {n(8)}
  scrollbar_left_pad = {n(20)}
  scrollbar_right_pad = 0
  scrollbar_top_pad = {n(40)}
  scrollbar_bottom_pad = {n(40)}
  scrollbar_frame = "track_*.png"
  scrollbar_thumb = "thumb_*.png"
}}
+ progress_bar {{
  id = "__timeout__"
  left = {left}
  top = 83%-{n(35)}
  width = {n(800)}
  height = {n(70)}
  highlight_style = "run_*.png"
  text = ""
  font = "Taoci Small Regular {small}"
}}
+ label {{
  id = "__timeout__"
  left = {left + n(822)}
  top = 83%-{n(12)}
  width = {n(120)}
  height = {n(28)}
  align = "left"
  color = "{TEXT}"
  font = "Taoci Small Regular {small}"
  text = "%d s"
}}
+ label {{
  left = {text}
  top = 89%
  width = {n(860)}
  height = {n(28)}
  align = "left"
  color = "{QUIET}"
  font = "Taoci Small Regular {small}"
  text = "@KEYMAP_SHORT@"
}}
+ image {{
  left = {e + n(12)}
  top = 83%-{n(1)}
  file = "groove.png"
}}
+ image {{
  left = {text}
  top = 18%
  file = "lockup.png"
}}
+ image {{
  left = {(e - cw) // 2 - n(4)}
  top = 50%-{ch // 2}
  file = "carved-{kind}.png"
}}
+ image {{
  left = 0
  top = 0
  width = {round(e + 24 * a)}
  height = 100%
  file = "slab-{name}.png"
}}
''')

def size(px):
    a = px / 26; h = SIZES[px][2]; d = OUT / str(px); n = lambda v: round(v * a)
    d.mkdir(parents=True, exist_ok=True)
    for name, e0 in SLABS.items(): save(slab(e0, a, h), d / f'slab-{name}.png')
    save(carved(a, 456, 26), d / 'carved-large.png'); save(carved(a, 250, 22), d / 'carved-small.png')
    save(svg(WORDMARK, (20, 18, 690, 212), n(293), n(90)), d / 'lockup.png')
    save(np.ones((max(n(2), 1), n(728), 3)) * hexc(GROOVE), d / 'groove.png')
    pads = n(200), n(50), n(37), n(37)
    nine(run(a, 31, RUN, 34, 30), d / 'select', *pads)
    nine(np.zeros((sum(pads[2:]) + 4, sum(pads[:2]) + 4, 4)), d / 'item', *pads)
    nine(run(a, 9, 330, 26, 16), d / 'run', n(110), n(24), n(18), n(18))
    nine(run(a, 200, RUN + 45, 34, 30, (26, 86, 12)), d / 'pane', n(98), n(44), n(72), n(72), tall=True)
    w = n(8); y, x = np.mgrid[0:4 * w, 0:w].astype(float)
    bar = np.dstack([np.ones((4 * w, w, 3)) * hexc(CELADON), np.clip(rrect(x, y, 0, 0, w, 4 * w, w / 2 - .5) + .5, 0, 1)])
    for k, q in (('n', bar[:w]), ('c', bar[w:w + 4]), ('s', bar[-w:])): save(q, d / f'thumb_{k}.png')
    track = np.dstack([np.ones((4, w, 3)) * hexc(GROOVE), np.zeros((4, w))]); t = max(n(2), 1)
    track[:, (w - t) // 2:(w - t) // 2 + t, 3] = 1; save(track, d / 'track_c.png')
    s = n(40)
    for cls, g in icons.CLASSES.items():
        tile, ink = (RED, CREAM) if g == 'taoci' else ('#F1EADB', CHAR)
        save(svg(f'<rect width="36" height="36" rx="5" fill="{tile}"/><g transform="translate(6 6)">'
                 f'{icons.glyph(g, ink, f"""<path d="{OUTER}"/><path d="{INNER}"/>""")}</g>', (0, 0, 36, 36), s, s), d / 'icons' / f'{cls}.png')
    for name in SLABS: theme(px, name, d)

def probe(w, h):
    """A font whose single letter is so big that GRUB refuses it (under 40 x 12 letters) on a screen below w x h."""
    cw, ch = max((w - 20) // 40, 1), max((h - 20) // 12, 1); name = f'Taoci Probe {w}x{h}'
    sec = lambda k, v: k + struct.pack('>I', len(v)) + v
    head = b''.join([sec(b'FILE', b'PFF2'), sec(b'NAME', name.encode() + b'\0'), sec(b'FAMI', b'Taoci Probe\0'), sec(b'WEIG', b'normal\0'),
                     sec(b'SLAN', b'normal\0'), *(sec(k, struct.pack('>H', v)) for k, v in
                     ((b'PTSZ', ch), (b'MAXW', cw), (b'MAXH', ch), (b'ASCE', ch), (b'DESC', 1)))])
    data = len(head) + 8 + 9 + 8
    p = OUT / 'probe' / f'{w}x{h}.pf2'; p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(head + sec(b'CHIX', struct.pack('>IBI', ord('M'), 0, data)) + b'DATA' + b'\xff' * 4 + struct.pack('>HHhhh', 1, 1, 0, 0, cw) + b'\x80')

need = lambda px, name: int((SLABS[name] + RUN) * px / 26)

def chooser():
    """taoci.cfg: measure the screen with the probe fonts, then pick size and slab."""
    def ask(w, h, yes, no, i):
        probe(w, h); t = '  ' * i
        return f'{t}if taoci_fits {w}x{h}; then\n{yes(i + 1)}{t}else\n{no(i + 1)}{t}fi\n'
    pick = lambda px, name: lambda i: f"{'  ' * i}set taoci_size={px}; set taoci_slab={name}\n"
    def width(px):
        h = SIZES[px][3] or 1
        return lambda i: ask(need(px, 'wide'), h, pick(px, 'wide'), lambda j: ask(need(px, 'mid'), h, pick(px, 'mid'), pick(px, 'narrow'), j), i)
    low = lambda i: ask(1, 690, width(19), lambda j: f"{'  ' * j}set gfxmode=1024x768,800x600,auto\n" + pick(19, 'narrow')(j), i)
    tree = ask(1, 1320, lambda i: ask(1, 1720, lambda j: ask(1, 2060, width(52), width(43), j), width(34), i),
               lambda i: ask(1, 1065, width(26), lambda j: ask(1, 840, width(22), low, j), i), 1)
    fonts = ''.join(f'''{'if' if k == 0 else 'elif'} [ "$taoci_size" = {px} ]; then set taoci_mono="Taoci Mono Regular {v[1]}"\n''' for k, (px, v) in enumerate(SIZES.items()))
    (OUT / 'taoci.cfg').write_text(f'''# Taoci GRUB theme: pick the layout for this screen. Written by draw.py.
# In: $taoci_dir, the folder of this file. Optional: $taoci_mode, $taoci_size and $taoci_slab for Secure Boot.
#
# GRUB has no variable for the screen size. It does refuse a terminal font that leaves fewer than 40 columns or
# 12 rows, so a font with one huge letter tells whether the screen is at least that big.
function taoci_fits {{
  loadfont $taoci_dir/probe/$1.pf2
  set gfxterm_font="Taoci Probe $1"
  terminal_output console
  terminal_output gfxterm
}}

insmod gfxterm
insmod gfxmenu
insmod png
insmod gfxterm_background
if loadfont $taoci_dir/probe/1x1320.pf2; then
{tree}  for f in menu small mono more; do
    loadfont $taoci_dir/$taoci_size/$f.pf2
  done
else
  # Secure Boot: GRUB only takes its built-in 16 px font and cannot measure the screen.
  if [ -z "$taoci_size" ]; then
    set taoci_mode=1024x768,auto; set taoci_size=19; set taoci_slab=narrow
  fi
  set gfxmode=$taoci_mode
fi
{fonts}fi
set gfxterm_font="$taoci_mono"
terminal_output console
if terminal_output gfxterm; then
  # the same colour as the start screen, so nothing flashes between the menu and the splash
  background_color "{CHAR}"
  set theme=$taoci_dir/$taoci_size/$taoci_slab.txt
  export theme
fi
set gfxterm_font="$taoci_mono"
export gfxterm_font
# plain text menu, when there are no graphics
set menu_color_normal=white/black
set menu_color_highlight=black/light-gray
''')
    # what grub-mkconfig names as the theme. GRUB uses it only if taoci.cfg cannot run, it fits every screen
    plain = (OUT / '19/narrow.txt').read_text()
    (OUT / 'theme.txt').write_text(re.sub(r'"([\w-]+(?:\*)?\.png)"', r'"19/\1"', plain))
    # the same table for the package's grub.d script, biggest first
    (OUT / 'layouts').write_text(''.join(f'{need(px, s)} {SIZES[px][3]} {px} {s}\n' for px in sorted(SIZES, reverse=True) for s in SLABS))

if __name__ == '__main__':
    for p in map(int, sys.argv[1:] or SIZES): size(p)
    chooser()
