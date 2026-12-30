import cairo, colorsys, json, math, os, random, subprocess, sys, threading, time
import gi
gi.require_version('Gtk', '3.0')
gi.require_version('Gio', '2.0')
gi.require_version('PangoCairo', '1.0')
from gi.repository import Gtk, Gdk, Gio, GLib, Pango, PangoCairo
try:
    gi.require_version('Rsvg', '2.0')
    from gi.repository import Rsvg
except Exception:
    Rsvg = None

# The light reaches this far in from the edge of the screen. The daemon leaves the same band out when it
# asks whether the screen changed (OWN_BAND in desktop_overlay.rs), so the moving light never counts.
GLOW = 30
CORNER_R = 26
CORNER = 60
TILE = 960
CARD_H = 64
CARD_W = 460
PROMPT_W = 540
PROMPT_H = 48
MEDIA_W = 300
# How long the light takes to run around the screen, and to run back.
OPEN_S = 0.9
CLOSE_S = 0.34
FONT = 'Geist, Ubuntu Sans, Cantarell, Inter, Sans'

WHO = {'name': 'Taskmaster', 'color': '#FF692C', 'face': None}
try:
    WHO.update({k: v for k, v in json.loads(sys.argv[1]).items() if v})
except Exception:
    pass


def rgb(hexa):
    h = str(hexa).lstrip('#')
    return tuple(int(h[i:i + 2], 16) / 255.0 for i in (0, 2, 4))

def mix(a, b, t):
    return tuple(x + (y - x) * t for x, y in zip(a, b))

def turned(c, deg, light=0.0):
    h, l, s = colorsys.rgb_to_hls(*c)
    return colorsys.hls_to_rgb((h + deg / 360.0) % 1.0, max(0.0, min(1.0, l + light)), s)

def luminance(c):
    lin = [v / 12.92 if v <= 0.03928 else ((v + 0.055) / 1.055) ** 2.4 for v in c]
    return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]

def under_white(c, ratio):
    """The colour, darkened until white words on it are easy to read."""
    for i in range(40):
        got = mix(c, (0.09, 0.05, 0.06), i / 40.0)
        if 1.05 / (luminance(got) + 0.05) >= ratio:
            return got
    return mix(c, (0.09, 0.05, 0.06), 1.0)

def css(c, a=1.0):
    return 'rgba(%d,%d,%d,%.3f)' % (*(round(v * 255) for v in c), a)


class Paint:
    """Every colour of the overlay, from the bot's own."""
    def __init__(self, body, turn=(24, -30)):
        # A grey bot keeps its grey card, but light needs a colour to be seen.
        h, l, s = colorsys.rgb_to_hls(*body)
        glow = colorsys.hls_to_rgb(h, max(l, 0.52), max(s, 0.62)) if s > 0.05 else body
        self.body = body
        self.glow = glow
        self.core = mix(glow, (1.0, 0.98, 0.94), 0.62)
        self.near = turned(glow, turn[0], 0.04)
        self.far = turned(glow, turn[1], 0.02)
        self.card = under_white(body, 4.9)
        self.card_top = mix(self.card, body, 0.34) if 1.05 / (luminance(mix(self.card, body, 0.34)) + 0.05) >= 4.5 else self.card
        self.deep = under_white(mix(body, (0.09, 0.05, 0.06), 0.45), 9.0)
        self.deep_top = mix(self.deep, body, 0.16)
        self.paper = mix(body, (1.0, 0.99, 0.965), 0.86)
        self.shade = mix(body, (0.078, 0.067, 0.051), 0.30)
        self.light = mix(body, (1.0, 0.992, 0.965), 0.58)

BOT = Paint(rgb(WHO['color']))
# Waiting for the person. Yellow, so that an orange bot changes too.
ASK = Paint(rgb('#FFC233'), (6, -20))


class Stage:
    """What all the windows share: the time, how far the light has run, and where it is."""
    def __init__(self):
        self.t0 = time.monotonic()
        self.now = 0.0
        self.mode = 'running'
        self.ask = 0.0
        self.prev_ask = 0.0
        self.reveal = 0.0
        self.closing_at = None
        self.head = 0.0
        self.speed = 260.0
        self.flares = []
        self.sparks = []
        self.reveal_sparks = []
        self.tick_count = 0
        self.still = False

    def step(self):
        t = time.monotonic() - self.t0
        dt = min(0.1, t - self.now)
        self.now = t
        self.tick_count += 1
        self.prev_ask = self.ask
        want = 1.0 if self.mode == 'needs_human' else 0.0
        self.ask += (want - self.ask) * min(1.0, dt * 5.0)
        if self.closing_at is not None:
            self.reveal = max(0.0, 1.0 - ((t - self.closing_at) / CLOSE_S) ** 2)
        elif self.still:
            self.reveal = 1.0
        else:
            self.reveal = 1.0 - (1.0 - min(1.0, t / OPEN_S)) ** 3
        self.speed += ((620.0 if acting() else 260.0) - self.speed) * min(1.0, dt * 2.0)
        if not self.still:
            self.head = (self.head + self.speed * dt) % LAP
        self.flares = [f for f in self.flares if t - f[2] < 0.7]
        self.sparks = []
        self.reveal_sparks = []
        if not self.still:
            calm = (1.0 - self.ask) * (1.0 if self.reveal >= 1.0 and self.closing_at is None else 0.0)
            if calm > 0.02:
                step_d = 3.0 + self.speed * 0.006
                for start in (0.0, LAP / 2.0):
                    for i in range(29, -1, -1):
                        k = 1.0 - i / 30.0
                        px, py = along(self.head + start - i * step_d)
                        self.sparks.append((px, py, 26.0 + 30.0 * k, calm * (0.10 * k + (0.85 if i == 0 else 0.0))))
            if 0.0 < self.reveal < 1.0:
                run = self.reveal * (sw + sh)
                for way in (1, -1):
                    px, py = along(sw / 2.0 - CORNER_R + way * min(run, LAP / 2.0))
                    self.reveal_sparks.append((px, py, 92.0, 1.0))

stage = Stage()


def round_path(cr, x, y, w, h, r):
    r = max(0.0, min(r, w / 2.0, h / 2.0))
    cr.new_sub_path()
    cr.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    cr.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    cr.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    cr.arc(x + r, y + r, r, math.pi, 3 * math.pi / 2)
    cr.close_path()

def clear(cr):
    cr.set_operator(cairo.OPERATOR_SOURCE)
    cr.set_source_rgba(0, 0, 0, 0)
    cr.paint()
    cr.set_operator(cairo.OPERATOR_OVER)

def along(s):
    """The point `s` pixels around the screen, clockwise from the top left corner."""
    r = CORNER_R - 3.0
    x0, y0, x1, y1 = 3.0, 3.0, sw - 3.0, sh - 3.0
    arc = math.pi * r / 2.0
    s %= LAP
    for (ax, ay, bx, by), (cx, cy, a0) in (
        ((x0 + r, y0, x1 - r, y0), (x1 - r, y0 + r, -math.pi / 2)),
        ((x1, y0 + r, x1, y1 - r), (x1 - r, y1 - r, 0.0)),
        ((x1 - r, y1, x0 + r, y1), (x0 + r, y1 - r, math.pi / 2)),
        ((x0, y1 - r, x0, y0 + r), (x0 + r, y0 + r, math.pi)),
    ):
        run = abs(bx - ax) + abs(by - ay)
        if s <= run:
            k = s / run
            return ax + (bx - ax) * k, ay + (by - ay) * k
        s -= run
        if s <= arc:
            a = a0 + (s / arc) * math.pi / 2
            return cx + r * math.cos(a), cy + r * math.sin(a)
        s -= arc
    return x0 + r, y0

def spark(color, size):
    """A soft ball of light."""
    surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, size, size)
    cr = cairo.Context(surf)
    c = size / 2.0
    g = cairo.RadialGradient(c, c, 0, c, c, c)
    g.add_color_stop_rgba(0.0, 1.0, 0.99, 0.95, 1.0)
    g.add_color_stop_rgba(0.16, *mix(color, (1, 1, 1), 0.55), 0.85)
    g.add_color_stop_rgba(0.45, *color, 0.30)
    g.add_color_stop_rgba(1.0, *color, 0.0)
    cr.set_source(g)
    cr.paint()
    return surf

def wave_tile(paint, layer):
    """One length of moving light. It repeats without a seam."""
    surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, TILE, GLOW)
    cr = cairo.Context(surf)
    cr.set_antialias(cairo.ANTIALIAS_NONE)
    w = 2.0 * math.pi / TILE
    for x in range(TILE):
        if layer == 0:
            lift = 0.5 + 0.28 * math.sin(x * w) + 0.22 * math.sin(x * w * 3 + 1.1)
            hue = 0.5 + 0.5 * math.sin(x * w + 0.6)
        else:
            lift = 0.42 + 0.30 * math.sin(x * w * 2 + 2.0) + 0.28 * math.sin(x * w * 5)
            hue = 0.5 + 0.5 * math.sin(x * w * 2 - 0.9)
        lift = max(0.0, min(1.0, lift))
        depth = 5.0 + lift * (GLOW - 6.0)
        color = mix(paint.near, paint.far, hue)
        g = cairo.LinearGradient(0, 0, 0, depth)
        g.add_color_stop_rgba(0.0, *mix(color, (1, 1, 1), 0.25), 0.62 * (0.35 + 0.65 * lift))
        g.add_color_stop_rgba(0.45, *color, 0.30 * (0.35 + 0.65 * lift))
        g.add_color_stop_rgba(1.0, *color, 0.0)
        cr.set_source(g)
        cr.rectangle(x, 0, 1, depth)
        cr.fill()
    return surf

def facing(tile, side):
    """The same light, for a side of the screen it was not drawn for."""
    if side == 'top':
        return tile
    w, h = (TILE, GLOW) if side == 'bottom' else (GLOW, TILE)
    surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, w, h)
    cr = cairo.Context(surf)
    if side == 'bottom':
        cr.transform(cairo.Matrix(1, 0, 0, -1, 0, GLOW))
    elif side == 'left':
        cr.transform(cairo.Matrix(0, 1, 1, 0, 0, 0))
    else:
        cr.transform(cairo.Matrix(0, 1, -1, 0, GLOW, 0))
    cr.set_source_surface(tile, 0, 0)
    cr.get_source().set_filter(cairo.FILTER_NEAREST)
    cr.paint()
    return surf

def still_light(paint, x, y, w, h):
    """The steady part of the light in one window. Drawn once."""
    fine = 4 if w <= CORNER and h <= CORNER else 1
    surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, w * fine, h * fine)
    cr = cairo.Context(surf)
    cr.scale(fine, fine)
    cr.translate(-x, -y)
    # What is left of the square corner outside the round one.
    cr.set_fill_rule(cairo.FILL_RULE_EVEN_ODD)
    cr.rectangle(-10, -10, sw + 20, sh + 20)
    round_path(cr, 0, 0, sw, sh, CORNER_R)
    cr.set_source_rgba(*mix(paint.glow, paint.core, 0.35), 0.96)
    cr.fill()
    cr.set_line_width(1.0 / fine)
    for i in range(GLOW * fine):
        d = i / float(fine)
        k = d / float(GLOW)
        a = 0.97 if d < 2 else 0.80 if d < 3 else 0.50 * math.exp(-d / 7.5) * (1.0 - k)
        cr.set_source_rgba(*(paint.core if d < 2 else mix(mix(paint.glow, paint.core, 0.4), paint.glow, min(1.0, k * 4))), a)
        mid = 0.5 / fine
        round_path(cr, d + mid, d + mid, sw - 2 * (d + mid), sh - 2 * (d + mid), CORNER_R - d)
        cr.stroke()
    if fine == 1:
        return surf
    small = cairo.ImageSurface(cairo.FORMAT_ARGB32, w, h)
    cr = cairo.Context(small)
    cr.scale(1.0 / fine, 1.0 / fine)
    cr.set_source_surface(surf, 0, 0)
    cr.get_source().set_filter(cairo.FILTER_BEST)
    cr.paint()
    return small

def set_up(win, x, y, w, h, through):
    vis = win.get_screen().get_rgba_visual()
    if vis:
        win.set_visual(vis)
    win.set_app_paintable(True)
    win.set_decorated(False)
    win.set_keep_above(True)
    win.set_skip_taskbar_hint(True)
    win.set_skip_pager_hint(True)
    win.stick()
    if through:
        win.connect('realize', lambda w_, *_: w_.get_window().input_shape_combine_region(cairo.Region(), 0, 0))
    win.set_default_size(w, h)
    win.resize(w, h)
    win.move(x, y)


class Light(Gtk.Window):
    """One piece of the living light around the screen: a strip along a side, or a corner. Clicks go
    through it, and nothing of it stands over the middle of the desktop.
    frequency x cardinality: 30 times a second x 8 windows, about 0.2 megapixel in all, copied from
    pictures that were drawn once."""
    def __init__(self, side, x, y, w, h):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.side, self.x, self.y, self.w, self.h = side, x, y, w, h
        self.set_accept_focus(False)
        set_up(self, x, y, w, h, True)
        self.base = {}
        self._edge_masks = {}
        self._had_spark = False
        self.connect('draw', self.on_draw)
        self.show_all()
        self.move(x, y)

    def _edge_mask(self, strength):
        q = 100 if strength >= 0.995 else int(round(strength * 100))
        mask = self._edge_masks.get(q)
        if mask is None:
            flat = self.side in ('top', 'bottom')
            size = self.w if flat else self.h
            mask = cairo.LinearGradient(self.x, 0, self.x + self.w, 0) if flat else cairo.LinearGradient(0, self.y, 0, self.y + self.h)
            soft = min(0.4, 150.0 / size)
            s_val = q / 100.0
            mask.add_color_stop_rgba(0, 0, 0, 0, 0)
            mask.add_color_stop_rgba(soft, 0, 0, 0, s_val)
            mask.add_color_stop_rgba(1 - soft, 0, 0, 0, s_val)
            mask.add_color_stop_rgba(1, 0, 0, 0, 0)
            if len(self._edge_masks) > 32:
                self._edge_masks.clear()
            self._edge_masks[q] = mask
        return mask

    def needs_draw(self):
        if len(self.side) != 2:
            return True
        if stage.reveal < 1.0 or stage.closing_at is not None or stage.flares or abs(stage.ask - stage.prev_ask) > 0.005:
            self._had_spark = True
            return True
        x0, y0, x1, y1 = self.x - 30.0, self.y - 30.0, self.x + self.w + 30.0, self.y + self.h + 30.0
        has_spark = any(x0 <= px <= x1 and y0 <= py <= y1 for px, py, _, _ in stage.sparks)
        if has_spark or self._had_spark:
            self._had_spark = has_spark
            return True
        return (stage.tick_count % 4) == 0

    def lit(self, cr):
        """Only as far as the light has come, from the middle of the top to the middle of the bottom."""
        if stage.reveal >= 1.0:
            return
        run = stage.reveal * (sw + sh)
        mid = sw / 2.0
        if self.y == 0 and self.side != 'left' and self.side != 'right':
            cr.rectangle(mid - run, 0, 2 * run, self.h)
        elif self.side in ('left', 'right'):
            cr.rectangle(self.x, 0, self.w, max(0.0, run - mid))
        else:
            left = max(0.0, run - mid - sh)
            floor = max(0.0, run - mid)
            if floor < sh:
                cr.rectangle(self.x, 0, self.w, floor)
            else:
                cr.rectangle(0, self.y, left + CORNER_R, self.h)
                cr.rectangle(sw - left - CORNER_R, self.y, left + CORNER_R, self.h)
        cr.clip()

    def look(self, cr, paint, key, strength):
        if strength <= 0.01:
            return
        if key not in self.base:
            self.base[key] = still_light(paint, self.x, self.y, self.w, self.h)
        breath = 0.5 + 0.5 * math.sin(stage.now * (3.4 if key == 'ask' else 1.7))
        if stage.still:
            breath = 1.0
        cr.set_source_surface(self.base[key], self.x, self.y)
        cr.paint_with_alpha(strength * ((0.72 + 0.28 * breath) if key == 'ask' else (0.88 + 0.12 * breath)))
        if len(self.side) == 2:
            return
        flat = self.side in ('top', 'bottom')
        ends = self._edge_mask(strength)
        for layer, pace in ((0, 34.0), (1, -52.0)):
            tile = tiles(key, layer, self.side)
            pat = cairo.SurfacePattern(tile)
            pat.set_extend(cairo.EXTEND_REPEAT)
            at = -((stage.now * pace) % TILE)
            pat.set_matrix(cairo.Matrix(1, 0, 0, 1, at - self.x, -self.y) if flat else cairo.Matrix(1, 0, 0, 1, -self.x, at - self.y))
            cr.set_source(pat)
            cr.mask(ends)

    def dab(self, cr, x, y, size, alpha):
        half = size / 2.0
        if x + half < self.x or x - half > self.x + self.w or y + half < self.y or y - half > self.y + self.h:
            return
        cr.save()
        cr.translate(x - half, y - half)
        cr.scale(size / SPARK.get_width(), size / SPARK.get_height())
        cr.set_source_surface(SPARK, 0, 0)
        cr.paint_with_alpha(max(0.0, min(1.0, alpha)))
        cr.restore()

    def on_draw(self, _, cr):
        clear(cr)
        cr.translate(-self.x, -self.y)
        cr.save()
        self.lit(cr)
        self.look(cr, BOT, 'bot', 1.0 - stage.ask)
        self.look(cr, ASK, 'ask', stage.ask)
        cr.restore()
        if stage.still:
            return False
        # Two lights chase each other around the screen while the bot works.
        for px, py, size, alpha in stage.sparks:
            self.dab(cr, px, py, size, alpha)
        # The ends of the light, while it runs around.
        for px, py, size, alpha in stage.reveal_sparks:
            self.dab(cr, px, py, size, alpha)
        # A click makes the nearest edges light up.
        for fx, fy, at in stage.flares:
            k = 1.0 - (stage.now - at) / 0.7
            for px, py, far in ((fx, 3, fy), (fx, sh - 3, sh - fy), (3, fy, fx), (sw - 3, fy, sw - fx)):
                self.dab(cr, px, py, 150.0 + 120.0 * (1 - k), k * k * max(0.0, 1.0 - far / (sh * 0.9)))
        return False


_tiles = {}
def tiles(key, layer, side):
    if (key, layer, side) not in _tiles:
        if (key, layer, 'top') not in _tiles:
            _tiles[key, layer, 'top'] = wave_tile(ASK if key == 'ask' else BOT, layer)
        _tiles[key, layer, side] = facing(_tiles[key, layer, 'top'], side)
    return _tiles[key, layer, side]


def words(cr, x, y, text, size, color, alpha=1.0, bold=False, width=None, lines=1):
    lay = PangoCairo.create_layout(cr)
    font = Pango.FontDescription(FONT)
    font.set_absolute_size(size * Pango.SCALE)
    font.set_weight(Pango.Weight.SEMIBOLD if bold else Pango.Weight.NORMAL)
    lay.set_font_description(font)
    lay.set_single_paragraph_mode(True)
    if lines > 1:
        lay.set_wrap(Pango.WrapMode.WORD_CHAR)
        lay.set_height(-lines)
    if width is not None:
        lay.set_width(int(width * Pango.SCALE))
        lay.set_ellipsize(Pango.EllipsizeMode.END)
    lay.set_text(text, -1)
    cr.set_source_rgba(*color, alpha)
    cr.move_to(x, y)
    PangoCairo.show_layout(cr, lay)
    return lay.get_pixel_size()

def card(cr, x, y, w, h, r, top, low, edge):
    """A solid key in the bot's colour, lit from above like the ones in the app."""
    for spread, alpha in ((9, 0.07), (6, 0.10), (3, 0.13), (1, 0.16)):
        round_path(cr, x - spread * 0.6, y - spread * 0.2 + 3, w + spread * 1.2, h + spread * 1.1, r + spread * 0.6)
        cr.set_source_rgba(0.12, 0.05, 0.03, alpha)
        cr.fill()
    g = cairo.LinearGradient(0, y, 0, y + h)
    g.add_color_stop_rgba(0, *top, 0.985)
    g.add_color_stop_rgba(1, *low, 0.985)
    round_path(cr, x, y, w, h, r)
    cr.set_source(g)
    cr.fill()
    g = cairo.LinearGradient(0, y, 0, y + h)
    g.add_color_stop_rgba(0, 1, 1, 1, 0.42)
    g.add_color_stop_rgba(0.4, *edge, 0.30)
    g.add_color_stop_rgba(1, *edge, 0.14)
    round_path(cr, x + 0.5, y + 0.5, w - 1, h - 1, r - 0.5)
    cr.set_source(g)
    cr.set_line_width(1.0)
    cr.stroke()


class Face:
    """The bot itself. It blinks, nods while it works, and looks at what it clicks."""
    SIZE = 46
    def __init__(self):
        self.face = WHO.get('face') if isinstance(WHO.get('face'), dict) else None
        self.look = [0.0, 0.0]
        self.want = [0.0, 0.0]
        self.back_at = 0.0
        self.blink_at = 2.2
        self.picture = None
        px = self.SIZE * 3
        surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, px, px)
        cr = cairo.Context(surf)
        try:
            to = {'@body': WHO['color'], '@shade': '#%02x%02x%02x' % tuple(round(v * 255) for v in BOT.shade), '@light': '#%02x%02x%02x' % tuple(round(v * 255) for v in BOT.light)}
            svg = self.face['svg']
            for k, v in to.items():
                svg = svg.replace(k, v)
            svg = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48" width="{px}" height="{px}"><g fill="{to["@body"]}">{svg}</g></svg>'
            box = Rsvg.Rectangle()
            box.x = box.y = 0
            box.width = box.height = px
            Rsvg.Handle.new_from_data(svg.encode()).render_document(cr, box)
        except Exception:
            self.face = {'x': 24, 'y': 23, 'gap': 5, 'scale': 1.6}
            cr.set_source_rgb(*BOT.body)
            cr.arc(px / 2, px / 2, px * 0.42, 0, 2 * math.pi)
            cr.fill()
            self.plain = True
        self.picture = surf
        dark = (0.08, 0.075, 0.07)
        self.ink = (1.0, 0.99, 0.96) if self.face.get('screen') else dark if self.face.get('pale') or luminance(BOT.body) >= 0.24 else (0.97, 0.965, 0.95)

    def glance(self, dx, dy):
        far = max(1.0, math.hypot(dx, dy))
        self.want = [dx / far, dy / far]
        self.back_at = stage.now + 1.6

    def draw(self, cr, cx, cy, busy):
        t = stage.now
        ask = stage.ask
        if t > self.back_at:
            # Between two clicks it looks around a little.
            self.want = [0.55 * math.sin(t * 0.9), 0.25 * math.sin(t * 0.63 + 1)]
        for i in (0, 1):
            self.look[i] += (self.want[i] - self.look[i]) * 0.22
        if t > self.blink_at + 0.16:
            self.blink_at = t + random.uniform(2.2, 5.0)
        shut = 0.0 if t < self.blink_at else math.sin(math.pi * min(1.0, (t - self.blink_at) / 0.16))
        hop = abs(math.sin(t * 5.2)) * 4.0 * ask
        nod = math.sin(t * (6.0 if busy else 2.4)) * (1.1 if busy else 0.7) * (1 - ask)
        if stage.still:
            shut = hop = nod = 0.0
        s = self.SIZE / 48.0
        cr.save()
        cr.translate(cx, cy + self.SIZE / 2.0)
        cr.scale(1.0 + 0.018 * nod, 1.0 - 0.018 * nod)
        cr.rotate(0.05 * self.look[0] * (1 - ask))
        cr.translate(-self.SIZE / 2.0, -self.SIZE - hop)
        cr.save()
        cr.scale(1 / 3.0, 1 / 3.0)
        cr.set_source_surface(self.picture, 0, 0)
        cr.paint()
        cr.restore()
        cr.scale(s, s)
        k = self.face['scale']
        h = 4.6 * k * (1.0 + 0.16 * ask)
        w = 2.4 * k
        open_h = max(1.1, h * (1.0 - shut))
        for way in (-1, 1):
            x = self.face['x'] + way * self.face['gap'] + self.look[0] * 1.5
            y = self.face['y'] + self.look[1] * 1.2
            round_path(cr, x - w / 2, y - open_h / 2, w, open_h, w / 2)
            cr.set_source_rgb(*self.ink)
            cr.fill()
        cr.restore()


class TopPill(Gtk.Window):
    """The bot in its own colour, with what it is doing now. Drag it, or it steps aside by itself."""
    EDGE = 14
    PAD = 18

    def __init__(self):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.reason = ''
        self.phase = 'Live'
        self.act_text = 'Working'
        self.stream_text = ''
        self.step = None
        self.dock = 'right'
        self.custom_x = None
        self.pw = int(min(CARD_W, max(320, sw - 2 * GLOW - 40)))
        self.ph = CARD_H
        self.win_w, self.win_h = self.pw + self.PAD * 2, self.ph + self.PAD * 2
        self.px, self.py = 0, max(0, GLOW + 6 - self.PAD)
        self.shown_x = None
        self.dragging = False
        self.drag_root = self.drag_px = 0
        self.emitted = None
        self.btn_hover = False
        self.btn = (self.PAD + self.pw - 72 - self.EDGE, self.PAD + (self.ph - 34) // 2, 72, 34)
        self.face = Face()
        self.line = ''
        self.was = ''
        self.turned_at = -9.0
        self.cards = {}
        self.set_accept_focus(False)
        set_up(self, 0, self.py, self.win_w, self.win_h, False)
        self.add_events(Gdk.EventMask.BUTTON_PRESS_MASK | Gdk.EventMask.BUTTON_RELEASE_MASK | Gdk.EventMask.POINTER_MOTION_MASK | Gdk.EventMask.LEAVE_NOTIFY_MASK)
        self.connect('draw', self.on_draw)
        self.connect('button-press-event', self.on_click)
        self.connect('button-release-event', self.on_release)
        self.connect('motion-notify-event', self.on_motion)
        self.connect('leave-notify-event', self.on_leave)
        self.relayout()
        self.show_all()
        self.relayout()

    def ends(self):
        return max(0, GLOW + 8 - self.PAD), max(0, sw - GLOW - 8 - self.pw - self.PAD)

    def primary(self):
        if stage.mode == 'needs_human':
            return ' '.join((self.reason or 'Waiting for your input').split())
        said = ' '.join((self.stream_text or '').split())
        if said:
            return said if len(said) <= 64 else '…' + said[-62:]
        return ' '.join((self.act_text or 'Working').split()) or 'Working'

    def secondary(self):
        if stage.mode == 'needs_human':
            return f"{WHO['name']} needs you · reply below or press Done"
        t = int(stage.now)
        if stage.mode == 'watching':
            return f"{WHO['name']} is learning from you · {t // 60}:{t % 60:02d}"
        parts = [WHO['name'], f'{t // 60}:{t % 60:02d}']
        if self.step:
            parts.insert(1, f'Step {self.step}')
        return ' · '.join(parts)

    def relayout(self):
        left, right = self.ends()
        if self.dock == 'left':
            self.px = left
        elif self.dock == 'custom' and self.custom_x is not None:
            self.px = max(left, min(right, int(self.custom_x)))
        else:
            self.px = right
        if self.shown_x is None or stage.still:
            self.shown_x = float(self.px)
        self.move(int(self.shown_x), self.py)
        self._emit_rect()
        self.queue_draw()

    def _emit_rect(self):
        rect = (self.px + self.PAD, self.py + self.PAD, self.pw, self.ph)
        if rect != self.emitted:
            self.emitted = rect
            say({'event': 'hud_rect', 'x': rect[0], 'y': rect[1], 'w': rect[2], 'h': rect[3], 'sw': sw, 'sh': sh})

    def tick(self):
        if not self.dragging and self.shown_x != self.px:
            self.shown_x += (self.px - self.shown_x) * 0.3
            if abs(self.px - self.shown_x) < 1.0:
                self.shown_x = float(self.px)
                self.let_through(False)
            self.move(int(round(self.shown_x)), self.py)
        now = self.primary()
        if now != self.line:
            # Words that stream in are not a new line. A new action is, and slides in.
            if not self.stream_text:
                self.was, self.turned_at = self.line, stage.now
            self.line = now
        self.queue_draw()

    def let_through(self, on):
        win = self.get_window()
        if win is not None:
            win.input_shape_combine_region(cairo.Region() if on else None, 0, 0)

    def dodge_from(self, x, y, src_w=None, src_h=None):
        lx = float(x) * (sw / float(src_w)) if src_w and float(src_w) > 0 else float(x)
        ly = float(y) * (sh / float(src_h)) if src_h and float(src_h) > 0 else float(y)
        hx, hy = self.px + self.PAD, self.py + self.PAD
        if (hx - 24) <= lx <= (hx + self.pw + 24) and (hy - 14) <= ly <= (hy + self.ph + 24):
            self.dock = 'left' if hx + self.pw / 2.0 > sw / 2.0 else 'right'
            self.custom_x = None
            # The click comes at once. It goes through while this slides away.
            self.let_through(True)
            self.relayout()
            return True
        return False

    def in_btn(self, x, y):
        bx, by, bw, bh = self.btn
        return bx <= x <= bx + bw and by <= y <= by + bh

    def on_motion(self, _, ev):
        if self.dragging:
            left, right = self.ends()
            self.dock = 'custom'
            self.custom_x = self.px = max(left, min(right, int(round(self.drag_px + ev.x_root - self.drag_root))))
            self.shown_x = float(self.px)
            self.move(self.px, self.py)
            return True
        h = self.in_btn(ev.x, ev.y)
        if h != self.btn_hover:
            self.btn_hover = h
            self.queue_draw()
        return False

    def on_leave(self, *_):
        self.btn_hover = False
        self.queue_draw()
        return False

    def on_click(self, _, ev):
        if ev.button != 1:
            return False
        if self.in_btn(ev.x, ev.y):
            say({'event': 'done' if stage.mode == 'needs_human' else 'stop'})
            return True
        self.dragging = True
        self.drag_root, self.drag_px = ev.x_root, self.px
        return True

    def on_release(self, _, ev):
        if ev.button == 1 and self.dragging:
            self.dragging = False
            left, right = self.ends()
            if abs(self.px - left) <= 60:
                self.dock, self.custom_x = 'left', None
            elif abs(self.px - right) <= 60:
                self.dock, self.custom_x = 'right', None
            self.relayout()
            return True
        return False

    def ground(self, key, paint):
        if key not in self.cards:
            surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, self.win_w, self.win_h)
            cr = cairo.Context(surf)
            p = self.PAD
            low, top = (paint.body, mix(paint.body, (1, 1, 1), 0.28)) if key == 'ask' else (paint.card, paint.card_top)
            card(cr, p, p, self.pw, self.ph, 22, top, low, paint.core)
            # The bot stands on a round piece of paper, so it is seen on its own colour.
            cr.arc(p + 34, p + self.ph / 2.0, 25, 0, 2 * math.pi)
            cr.set_source_rgb(*paint.paper)
            cr.fill()
            self.cards[key] = surf
        return self.cards[key]

    def on_draw(self, _, cr):
        clear(cr)
        come = 1.0 if stage.still else max(0.0, min(1.0, (stage.reveal - 0.45) / 0.45))
        if come <= 0.0:
            return False
        use_group = come < 1.0
        if use_group:
            cr.push_group()
            cr.translate(0, -26.0 * (1.0 - come) ** 2)
        p, ph = self.PAD, self.ph
        ask = stage.ask
        cr.set_source_surface(self.ground('bot', BOT), 0, 0)
        cr.paint()
        if ask > 0.01:
            cr.set_source_surface(self.ground('ask', ASK), 0, 0)
            cr.paint_with_alpha(ask)
        busy = acting()
        if busy and not stage.still:
            # A slow shine runs over it while the bot acts.
            cr.save()
            round_path(cr, p, p, self.pw, ph, 22)
            cr.clip()
            at = p - 160 + ((stage.now * 210.0) % (self.pw + 520.0))
            g = cairo.LinearGradient(at, p, at + 130, p + 34)
            g.add_color_stop_rgba(0, 1, 1, 1, 0)
            g.add_color_stop_rgba(0.5, 1, 1, 1, 0.15 * (1 - ask))
            g.add_color_stop_rgba(1, 1, 1, 1, 0)
            cr.set_source(g)
            cr.rectangle(at - 40, p, 210, ph)
            cr.fill()
            cr.restore()
        self.face.draw(cr, p + 34, p + ph / 2.0, busy)
        bx, by, bw, bh = self.btn
        tx = p + 72
        room = bx - 14 - tx
        done = stage.mode == 'needs_human'
        ink = mix((1, 1, 1), (0.16, 0.09, 0.02), ask)
        long = done and words(cr, -9999, -999, self.line, 15, ink, 0.0, True)[0] > room
        if long:
            # A question is read whole before anything else.
            high = words(cr, -9999, -999, self.line, 14, ink, 0.0, True, room, 2)[1]
            words(cr, tx, p + (ph - high) / 2.0, self.line, 14, ink, 1.0, True, room, 2)
        else:
            cr.save()
            cr.rectangle(tx, p + 9, room, 25)
            cr.clip()
            k = 1.0 if stage.still else min(1.0, (stage.now - self.turned_at) / 0.26)
            k = 1.0 - (1.0 - k) ** 3
            if k < 1.0 and self.was:
                words(cr, tx, p + 11 - 25 * k, self.was, 15, ink, 1.0 - k, True, room)
            words(cr, tx, p + 11 + 25 * (1 - k), self.line, 15, ink, k, True, room)
            cr.restore()
            words(cr, tx, p + 34, self.secondary(), 12.5, ink, 0.90, False, room)
        round_path(cr, bx, by, bw, bh, 12)
        if done:
            cr.set_source_rgba(0.16, 0.09, 0.02, 1.0 if self.btn_hover else 0.9)
        else:
            cr.set_source_rgba(1, 1, 1, 0.30 if self.btn_hover else 0.18)
        cr.fill()
        ink = (1, 1, 1)
        label = 'Done' if done or stage.mode == 'watching' else 'Stop'
        lw = words(cr, -999, -999, label, 14, ink, 0.0, True)[0]
        if done:
            words(cr, bx + (bw - lw) / 2.0, by + 8, label, 14, ink, 1.0, True)
        else:
            left = bx + (bw - lw - 16) / 2.0
            round_path(cr, left, by + bh / 2.0 - 4.5, 9, 9, 2.4)
            cr.set_source_rgb(1, 1, 1)
            cr.fill()
            words(cr, left + 16, by + 8, label, 14, ink, 1.0, True)
        if use_group:
            cr.pop_group_to_source()
            cr.paint_with_alpha(come)
        return False


class BottomPromptBar(Gtk.Window):
    """The line at the bottom to steer the bot, or to answer it.
    Never steals focus on map; click to type a live steer or handoff reply and press Enter."""
    def __init__(self, min_left):
        super().__init__(type=Gtk.WindowType.TOPLEVEL)
        self.mode = 'running'
        self.focused = False
        self.pw = int(min(PROMPT_W, max(280, sw - GLOW - 8 - min_left)))
        self.ph = PROMPT_H
        self.set_type_hint(Gdk.WindowTypeHint.UTILITY)
        self.set_accept_focus(True)
        self.set_focus_on_map(False)
        set_up(self, 0, 0, self.pw, self.ph, False)

        look = Gtk.CssProvider()
        look.load_from_data(f"""
        window.tm-prompt-win {{ background-color: transparent; }}
        @define-color placeholder_text_color rgba(255,255,255,0.74);
        entry.tm-prompt-entry {{
            background: transparent; border: none; box-shadow: none; outline: none;
            color: #FFFFFF; caret-color: {css(BOT.core)}; font-size: 14px; padding: 0 6px; min-height: 30px;
        }}
        entry.tm-prompt-entry:focus {{ outline: none; box-shadow: none; }}
        button.tm-prompt-send {{
            background: {css(BOT.paper)}; color: {css(BOT.deep)}; border: none; border-radius: 12px;
            font-size: 13px; font-weight: 600; padding: 3px 15px; min-height: 28px; box-shadow: none; text-shadow: none;
        }}
        button.tm-prompt-send:hover {{ background: #FFFFFF; }}
        button.tm-prompt-send:disabled {{ background: rgba(255,255,255,0.12); color: rgba(255,255,255,0.72); }}
        """.encode())
        Gtk.StyleContext.add_provider_for_screen(self.get_screen(), look, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
        self.get_style_context().add_class('tm-prompt-win')

        box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        box.set_margin_start(14)
        box.set_margin_end(10)
        box.set_margin_top(8)
        box.set_margin_bottom(8)

        self.entry = Gtk.Entry()
        self.entry.get_style_context().add_class('tm-prompt-entry')
        self.entry.set_has_frame(False)
        self.entry.set_hexpand(True)
        self.entry.set_placeholder_text(f"Tell {WHO['name']} something…")
        self.entry.connect('activate', self.on_submit)
        self.entry.connect('changed', self.on_changed)
        self.entry.connect('focus-in-event', self.on_focus_in)
        self.entry.connect('focus-out-event', self.on_focus_out)
        self.entry.connect('key-press-event', self.on_key_press)

        self.send_btn = Gtk.Button(label='Send')
        self.send_btn.get_style_context().add_class('tm-prompt-send')
        self.send_btn.set_sensitive(False)
        self.send_btn.set_can_focus(False)
        self.send_btn.connect('clicked', self.on_submit)

        box.pack_start(self.entry, True, True, 0)
        box.pack_end(self.send_btn, False, False, 0)
        self.add(box)

        self.connect('draw', self.on_draw)
        self.px = max(min_left, min(max(min_left, sw - GLOW - 8 - self.pw), int((sw - self.pw) / 2)))
        self.py = sh - GLOW - self.ph - 8
        self.move(self.px, self.py)
        self.show_all()
        self.move(self.px, self.py)
        self._emit_rect()

    def _emit_rect(self):
        sys.stdout.write(json.dumps({
            'event': 'prompt_rect',
            'x': self.px,
            'y': self.py,
            'w': self.pw,
            'h': self.ph,
            'sw': sw,
            'sh': sh,
        }) + '\n')
        sys.stdout.flush()

    def set_mode(self, mode):
        self.mode = mode
        if mode == 'needs_human':
            self.entry.set_placeholder_text(f"Answer {WHO['name']}…")
            self.send_btn.set_label('Reply')
        elif mode == 'watching':
            self.entry.set_placeholder_text('Say why, or what is different each time…')
            self.send_btn.set_label('Add')
        else:
            self.entry.set_placeholder_text(f"Tell {WHO['name']} something…")
            self.send_btn.set_label('Send')
        self.queue_draw()

    def on_changed(self, *_):
        has_text = bool((self.entry.get_text() or '').strip())
        self.send_btn.set_sensitive(has_text)

    def on_focus_in(self, *_):
        self.focused = True
        self.queue_draw()
        return False

    def on_focus_out(self, *_):
        self.focused = False
        self.queue_draw()
        return False

    def on_key_press(self, _, ev):
        if ev.keyval == Gdk.KEY_Escape:
            self.set_focus(None)
            self.focused = False
            self.queue_draw()
            return True
        return False

    def on_submit(self, *_):
        text = (self.entry.get_text() or '').strip()
        if not text:
            return
        self.entry.set_text('')
        self.send_btn.set_sensitive(False)
        self.entry.set_placeholder_text('Sent')
        sys.stdout.write(json.dumps({'event': 'steer', 'text': text}) + '\n')
        sys.stdout.flush()
        GLib.timeout_add(1400, self._restore_placeholder)

    def _restore_placeholder(self):
        self.set_mode(self.mode)
        return False

    def on_draw(self, _, cr):
        clear(cr)
        flat_card(cr, self.pw, self.ph, ASK.core if self.mode == 'needs_human' else BOT.core, 0.95 if self.focused or self.mode == 'needs_human' else 0.42)
        return False


def flat_card(cr, w, h, edge, strength):
    g = cairo.LinearGradient(0, 0, 0, h)
    g.add_color_stop_rgba(0, *BOT.deep_top, 0.975)
    g.add_color_stop_rgba(1, *BOT.deep, 0.975)
    round_path(cr, 0.5, 0.5, w - 1, h - 1, 17)
    cr.set_source(g)
    cr.fill_preserve()
    cr.set_source_rgba(*edge, strength)
    cr.set_line_width(1.0 if strength < 0.9 else 1.6)
    cr.stroke()


class MediaPill(Gtk.Window):
    """Zero-focus bottom-left Spotify / MPRIS media & audio utility dock.
    Clicks never steal keyboard focus from Taskmaster; scroll adjusts volume."""
    def __init__(self):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.pw = int(min(MEDIA_W, max(230, int(sw * 0.22))))
        self.ph = PROMPT_H
        self.px = GLOW + 8
        self.py = sh - GLOW - self.ph - 8
        self.player_bus = None
        self.title = 'Audio'
        self.subtitle = ''
        self.playing = False
        self.muted = False
        self._last_mute_poll = 0.0
        self._last_drawn = None
        self.hover_btn = None
        self._bus = None
        try:
            self._bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        except Exception:
            self._bus = None

        # 4 right-aligned vector icon buttons: prev, play, next, mute
        btn_s = 26
        gap = 3
        right_pad = 10
        by = int((self.ph - btn_s) / 2)
        self.btns = {}
        names = ['prev', 'play', 'next', 'mute']
        total_w = len(names) * btn_s + (len(names) - 1) * gap
        start_x = self.pw - right_pad - total_w
        for idx, name in enumerate(names):
            self.btns[name] = (start_x + idx * (btn_s + gap), by, btn_s, btn_s)
        self.text_max_w = max(60, start_x - 20)

        self.set_accept_focus(False)
        set_up(self, self.px, self.py, self.pw, self.ph, False)
        self.add_events(
            Gdk.EventMask.BUTTON_PRESS_MASK
            | Gdk.EventMask.POINTER_MOTION_MASK
            | Gdk.EventMask.LEAVE_NOTIFY_MASK
            | Gdk.EventMask.SCROLL_MASK
        )
        self.connect('draw', self.on_draw)
        self.connect('button-press-event', self.on_click)
        self.connect('motion-notify-event', self.on_motion)
        self.connect('leave-notify-event', self.on_leave)
        self.connect('scroll-event', self.on_scroll)
        self.show_all()
        self.move(self.px, self.py)
        self._emit_rect()
        self.refresh_mpris()

    def _emit_rect(self):
        sys.stdout.write(json.dumps({
            'event': 'media_rect',
            'x': self.px,
            'y': self.py,
            'w': self.pw,
            'h': self.ph,
            'sw': sw,
            'sh': sh,
        }) + '\n')
        sys.stdout.flush()

    def _hit(self, x, y):
        for name, (bx, by, bw, bh) in self.btns.items():
            if bx <= x <= bx + bw and by <= y <= by + bh:
                return name
        return None

    def _read_player(self, dest):
        if self._bus is None:
            return None
        try:
            st = self._bus.call_sync(
                dest, '/org/mpris/MediaPlayer2', 'org.freedesktop.DBus.Properties', 'Get',
                GLib.Variant('(ss)', ('org.mpris.MediaPlayer2.Player', 'PlaybackStatus')),
                None, Gio.DBusCallFlags.NONE, 250, None,
            ).unpack()[0]
            meta = self._bus.call_sync(
                dest, '/org/mpris/MediaPlayer2', 'org.freedesktop.DBus.Properties', 'Get',
                GLib.Variant('(ss)', ('org.mpris.MediaPlayer2.Player', 'Metadata')),
                None, Gio.DBusCallFlags.NONE, 250, None,
            ).unpack()[0] or {}
            title = str(meta.get('xesam:title') or '').strip()
            artists = meta.get('xesam:artist') or []
            artist = ', '.join(str(a) for a in artists if a).strip() if isinstance(artists, (list, tuple)) else str(artists).strip()
            return (st == 'Playing', title, artist)
        except Exception:
            return None

    def refresh_mpris(self):
        clock = time.strftime('%H:%M')
        picked_bus = None
        picked_title = None
        picked_sub = None
        picked_playing = False
        spotify_seen = False

        if self._bus is not None:
            try:
                names = self._bus.call_sync(
                    'org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus', 'ListNames',
                    None, None, Gio.DBusCallFlags.NONE, 300, None,
                ).unpack()[0]
                players = [n for n in names if n.startswith('org.mpris.MediaPlayer2.')]
                spotify_seen = any('spotify' in p.lower() for p in players)
                players.sort(key=lambda p: (0 if 'spotify' in p.lower() else 1, p))
                fallback = None
                for dest in players:
                    info = self._read_player(dest)
                    if info is None:
                        continue
                    is_playing, t, a = info
                    if not t:
                        t = 'Spotify' if 'spotify' in dest.lower() else dest.split('.')[-1].capitalize()
                    if is_playing:
                        picked_bus, picked_playing, picked_title, picked_sub = dest, True, t, a
                        break
                    if fallback is None:
                        fallback = (dest, is_playing, t, a)
                if picked_bus is None and fallback is not None:
                    picked_bus, picked_playing, picked_title, picked_sub = fallback
            except Exception:
                pass

        if picked_title:
            self.player_bus = picked_bus
            self.playing = picked_playing
            self.title = picked_title
            self.subtitle = f"{picked_sub} · {clock}" if picked_sub else clock
        elif spotify_seen:
            self.player_bus = 'org.mpris.MediaPlayer2.spotify'
            self.title = 'Spotify'
            self.subtitle = f"{clock} · Media keys"
        else:
            self.player_bus = None
            self.playing = False
            self.title = 'Audio'
            self.subtitle = f"{clock} · Scroll vol"

        self._poll_mute()
        state_key = (self.title, self.subtitle, self.playing, self.muted)
        if state_key != self._last_drawn:
            self._last_drawn = state_key
            self.queue_draw()
        return True

    def _poll_mute(self, force=False):
        now = time.monotonic()
        if not force and (now - self._last_mute_poll) < 15.0:
            return
        self._last_mute_poll = now
        try:
            out = subprocess.check_output(
                ['wpctl', 'get-volume', '@DEFAULT_AUDIO_SINK@'],
                stderr=subprocess.DEVNULL, timeout=0.3,
            ).decode('utf-8', 'ignore')
            self.muted = 'MUTED' in out.upper()
        except Exception:
            pass

    def _mpris_action(self, method, fallback_key):
        if self._bus is not None and self.player_bus:
            try:
                self._bus.call_sync(
                    self.player_bus, '/org/mpris/MediaPlayer2', 'org.mpris.MediaPlayer2.Player', method,
                    None, None, Gio.DBusCallFlags.NONE, 350, None,
                )
                if method == 'PlayPause':
                    self.playing = not self.playing
                GLib.timeout_add(220, lambda: (self.refresh_mpris(), False)[1])
                self.queue_draw()
                return
            except Exception:
                pass
        if method == 'PlayPause':
            self.playing = not self.playing
            self.queue_draw()
        sys.stdout.write(json.dumps({'event': 'media_key', 'key': fallback_key}) + '\n')
        sys.stdout.flush()

    def _toggle_mute(self):
        try:
            subprocess.Popen(['wpctl', 'set-mute', '@DEFAULT_AUDIO_SINK@', 'toggle'],
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            self.muted = not self.muted
            self.queue_draw()
        except Exception:
            try:
                subprocess.Popen(['pactl', 'set-sink-mute', '@DEFAULT_SINK@', 'toggle'],
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                self.muted = not self.muted
                self.queue_draw()
            except Exception:
                pass

    def on_scroll(self, _, ev):
        step = '5%+' if ev.direction == Gdk.ScrollDirection.UP else '5%-'
        try:
            subprocess.Popen(['wpctl', 'set-volume', '-l', '1.0', '@DEFAULT_AUDIO_SINK@', step],
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        except Exception:
            pass
        return True

    def on_motion(self, _, ev):
        h = self._hit(ev.x, ev.y)
        if h != self.hover_btn:
            self.hover_btn = h
            self.queue_draw()
        return False

    def on_leave(self, *_):
        if self.hover_btn is not None:
            self.hover_btn = None
            self.queue_draw()
        return False

    def on_click(self, _, ev):
        if ev.button != 1:
            return False
        hit = self._hit(ev.x, ev.y)
        if hit == 'prev':
            self._mpris_action('Previous', 'XF86AudioPrev')
            return True
        if hit == 'play':
            self._mpris_action('PlayPause', 'XF86AudioPlay')
            return True
        if hit == 'next':
            self._mpris_action('Next', 'XF86AudioNext')
            return True
        if hit == 'mute':
            self._toggle_mute()
            return True
        return False

    def on_draw(self, _, cr):
        clear(cr)
        flat_card(cr, self.pw, self.ph, BOT.core, 0.30)
        words(cr, 16, 7, self.title, 13, (1, 1, 1), 1.0, True, self.text_max_w - 4)
        words(cr, 16, 26, self.subtitle, 11.5, (1, 1, 1), 0.78, False, self.text_max_w - 4)

        # Crisp geometric Cairo vector media icons
        for name, (bx, by, bw, bh) in self.btns.items():
            if self.hover_btn == name:
                round_path(cr, bx, by, bw, bh, 7.0)
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.11)
                cr.fill()
            cx = bx + bw / 2.0
            cy = by + bh / 2.0
            cr.set_source_rgba(0.94, 0.94, 0.96, 1.0 if self.hover_btn == name else 0.84)
            if name == 'prev':
                cr.rectangle(cx - 5.2, cy - 4.2, 1.6, 8.4)
                cr.fill()
                cr.move_to(cx + 4.8, cy - 4.4)
                cr.line_to(cx - 2.6, cy)
                cr.line_to(cx + 4.8, cy + 4.4)
                cr.close_path()
                cr.fill()
            elif name == 'play':
                if self.playing:
                    cr.rectangle(cx - 4.0, cy - 4.6, 2.8, 9.2)
                    cr.rectangle(cx + 1.2, cy - 4.6, 2.8, 9.2)
                    cr.fill()
                else:
                    cr.move_to(cx - 3.6, cy - 4.8)
                    cr.line_to(cx + 5.0, cy)
                    cr.line_to(cx - 3.6, cy + 4.8)
                    cr.close_path()
                    cr.fill()
            elif name == 'next':
                cr.move_to(cx - 4.8, cy - 4.4)
                cr.line_to(cx + 2.6, cy)
                cr.line_to(cx - 4.8, cy + 4.4)
                cr.close_path()
                cr.fill()
                cr.rectangle(cx + 3.6, cy - 4.2, 1.6, 8.4)
                cr.fill()
            elif name == 'mute':
                cr.move_to(cx - 5.2, cy - 2.2)
                cr.line_to(cx - 2.4, cy - 2.2)
                cr.line_to(cx + 1.0, cy - 5.0)
                cr.line_to(cx + 1.0, cy + 5.0)
                cr.line_to(cx - 2.4, cy + 2.2)
                cr.line_to(cx - 5.2, cy + 2.2)
                cr.close_path()
                cr.fill()
                cr.set_line_width(1.3)
                if self.muted:
                    cr.move_to(cx + 2.8, cy - 2.6)
                    cr.line_to(cx + 6.4, cy + 2.6)
                    cr.move_to(cx + 6.4, cy - 2.6)
                    cr.line_to(cx + 2.8, cy + 2.6)
                    cr.stroke()
                else:
                    cr.arc(cx + 1.4, cy, 3.2, -0.8, 0.8)
                    cr.stroke()
        return False


class ClickRipple(Gtk.Window):
    """Where the bot clicked: two rings and a few sparks in its colour. Never a second pointer."""
    SIZE = 150
    LASTS = 0.55

    def __init__(self):
        super().__init__(type=Gtk.WindowType.POPUP)
        self.click_ts = 0.0
        self.on = False
        self.at = (75.0, 75.0)
        self.bits = []
        self.set_accept_focus(False)
        set_up(self, 0, 0, self.SIZE, self.SIZE, True)
        self.connect('draw', self.on_draw)

    def pulse_at(self, x, y, clicked=False, src_w=None, src_h=None):
        if not clicked:
            return
        tx, ty = float(x), float(y)
        if src_w and src_h and float(src_w) > 0 and float(src_h) > 0:
            tx, ty = tx * (sw / float(src_w)), ty * (sh / float(src_h))
        half = self.SIZE // 2
        wx = max(0, min(sw - self.SIZE, int(round(tx)) - half))
        wy = max(0, min(sh - self.SIZE, int(round(ty)) - half))
        self.at = (tx - wx, ty - wy)
        self.click_ts = stage.now
        self.bits = [(i * math.pi / 4 + random.uniform(-0.2, 0.2), random.uniform(30, 58), random.uniform(2.0, 3.6)) for i in range(8)]
        stage.flares.append((tx, ty, stage.now))
        pill.face.glance(tx - (pill.px + pill.PAD + 34), ty - (pill.py + pill.PAD + 32))
        self.move(wx, wy)
        if not self.on:
            self.on = True
            self.show_all()
            self.move(wx, wy)
        self.queue_draw()

    def tick(self):
        if not self.on:
            return
        if stage.now - self.click_ts >= self.LASTS:
            self.on = False
            self.hide()
        else:
            self.queue_draw()

    def on_draw(self, _, cr):
        clear(cr)
        p = min(1.0, max(0.0, (stage.now - self.click_ts) / self.LASTS))
        out = 1.0 - (1.0 - p) ** 3
        cx, cy = self.at
        g = cairo.RadialGradient(cx, cy, 0, cx, cy, 16 + 34 * out)
        g.add_color_stop_rgba(0, *BOT.core, 0.55 * (1 - p))
        g.add_color_stop_rgba(1, *BOT.glow, 0.0)
        cr.set_source(g)
        cr.arc(cx, cy, 16 + 34 * out, 0, 2 * math.pi)
        cr.fill()
        for r, w, c, a in ((6 + 40 * out, 3.6 * (1 - p) + 0.6, BOT.glow, 0.95), (3 + 24 * out, 2.2 * (1 - p) + 0.4, BOT.core, 1.0)):
            cr.arc(cx, cy, r, 0, 2 * math.pi)
            cr.set_source_rgba(*c, a * (1 - p))
            cr.set_line_width(w)
            cr.stroke()
        for angle, far, size in ([] if stage.still else self.bits):
            d = 10 + far * out
            cr.arc(cx + d * math.cos(angle), cy + d * math.sin(angle), size * (1 - p), 0, 2 * math.pi)
            cr.set_source_rgba(*mix(BOT.near, BOT.core, 0.4), 1 - p)
            cr.fill()
        return False


def say(event):
    sys.stdout.write(json.dumps(event) + '\n')
    sys.stdout.flush()

def acting():
    return stage.mode != 'needs_human' and pill is not None and pill.phase not in ('Thinking', 'Live')

screen = Gdk.Screen.get_default()
sw = screen.get_width()
sh = screen.get_height()
LAP = 2 * (sw + sh - 12) - 8 * (CORNER_R - 3.0) + 2 * math.pi * (CORNER_R - 3.0)
SPARK = spark(BOT.glow, 64)
# The person asked their desktop for less movement.
stage.still = not Gtk.Settings.get_default().get_property('gtk-enable-animations')
stage.head = sw / 2.0

pill = None
lights = [
    Light('top', CORNER, 0, max(1, sw - 2 * CORNER), GLOW),
    Light('bottom', CORNER, sh - GLOW, max(1, sw - 2 * CORNER), GLOW),
    Light('left', 0, CORNER, GLOW, max(1, sh - 2 * CORNER)),
    Light('right', sw - GLOW, CORNER, GLOW, max(1, sh - 2 * CORNER)),
    Light('tl', 0, 0, CORNER, CORNER),
    Light('tr', sw - CORNER, 0, CORNER, CORNER),
    Light('bl', 0, sh - CORNER, CORNER, CORNER),
    Light('br', sw - CORNER, sh - CORNER, CORNER, CORNER),
]
pill = TopPill()
media_pill = MediaPill()
prompt_bar = BottomPromptBar(media_pill.px + media_pill.pw + 14)
ripple_win = ClickRipple()

def on_tick():
    stage.step()
    if stage.closing_at is not None and stage.reveal <= 0.0:
        Gtk.main_quit()
        return False
    for piece in lights:
        if piece.needs_draw():
            piece.queue_draw()
    pill.tick()
    ripple_win.tick()
    come = 1.0 if stage.still else max(0.0, min(1.0, (stage.reveal - 0.6) / 0.4))
    if come != on_tick.come:
        on_tick.come = come
        media_pill.set_opacity(come)
        prompt_bar.set_opacity(come)
    return not stage.still
on_tick.come = None

def apply_cmd(msg):
    cmd = msg.get('cmd')
    if cmd == 'close':
        if stage.still:
            Gtk.main_quit()
        elif stage.closing_at is None:
            stage.closing_at = stage.now
    elif cmd in ('state', 'act'):
        if cmd == 'state':
            stage.mode = msg.get('mode', 'running')
            pill.reason = msg.get('reason', '') or ''
            prompt_bar.set_mode(stage.mode)
        if cmd == 'act' or msg.get('phase') is not None:
            pill.phase = str(msg.get('phase') or 'Live')
        if cmd == 'act' or msg.get('text') is not None:
            pill.act_text = str(msg.get('text') or '')
        # Planning has no number of its own. The last one stays.
        if msg.get('step'):
            pill.step = int(msg['step'])
        pill.relayout()
    elif cmd == 'stream':
        pill.stream_text = str(msg.get('text') or '')
    elif cmd == 'dodge':
        if msg.get('x') is not None and msg.get('y') is not None:
            pill.dodge_from(msg['x'], msg['y'], msg.get('src_w'), msg.get('src_h'))
    elif cmd == 'cursor':
        if msg.get('x') is not None and msg.get('y') is not None:
            ripple_win.pulse_at(msg['x'], msg['y'], bool(msg.get('click')), msg.get('src_w'), msg.get('src_h'))
    if stage.still and cmd != 'close':
        on_tick()
    return False

def reader():
    for line in sys.stdin:
        try:
            GLib.idle_add(apply_cmd, json.loads(line))
        except Exception:
            pass
    GLib.idle_add(Gtk.main_quit)

if __name__ == '__main__':
    if stage.still:
        on_tick()
    else:
        GLib.timeout_add(33, on_tick)
    GLib.timeout_add(2000, media_pill.refresh_mpris)
    threading.Thread(target=reader, daemon=True).start()
    Gtk.main()
