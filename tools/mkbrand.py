#!/usr/bin/env python3
"""Draw the Native PeerTube brand masters: `assets/logo-master.png` and `assets/splash-master.png`.

    python3 tools/mkbrand.py
    python3 tools/mkicons.py assets/logo-master.png --splash=assets/splash-master.png

The mark is PeerTube for webOS's icon (an orange screen with a play button over three linked
peers) redrawn as a solid object, the way Native PeerTube redrew its box:

* the screen sits in a thick charcoal set: a lit bezel, its depth showing along the right and
  bottom edges, a recessed glass with a soft gloss, and a shadow on the floor;
* the play button is faceted into three triangles, lit like a low pyramid standing on the screen.
  Three triangles making one play shape is also how PeerTube's own logo is built, so the mark
  belongs to the family without copying the logo (whose shapes and colours are Framasoft's);
* the set stands on three peers, glossy beads on a rod: the network a PeerTube video is shared
  across holds the picture up.

Everything is drawn here from geometry (no traced artwork), the wordmark is set in the app's own
bold face so the splash and the UI share one typeface, and the whole image is rendered at 4x and
downsampled so edges come out anti-aliased.

Coordinates are fractions of the square canvas, so the same drawing serves the 1254 px icon
master and the smaller mark placed on the splash.
"""
import math
import pathlib
import sys

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = pathlib.Path(__file__).resolve().parent.parent
# Supersampling factor: draw at SS times the output size, then downsample.
SS = 4

# The tile colour. `pkg/appinfo.json`'s `iconColor` must equal it (ci/check-package.py compares
# the icon's corner pixel against `iconColor`), so change both together.
BG = (14, 11, 9)
# The screen's orange (PeerTube for webOS's accent), from the lit corner to the shaded one.
ORANGE_HOT = (255, 140, 52)
ORANGE = (241, 104, 13)
ORANGE_DEEP = (196, 76, 6)
# The set's charcoal bezel, and its depth from the lit edge to the far one. Orange, grey and
# charcoal are PeerTube's own palette, so the set reads as PeerTube rather than as any orange
# video brand.
BEZEL_LIGHT = (78, 72, 68)
BEZEL = (44, 40, 38)
BEZEL_SIDE_LIGHT = (34, 31, 29)
BEZEL_SIDE_DARK = (20, 18, 17)
# The play pyramid's three facets, lit from the top left: cream, light grey, and a deeper grey.
FACET_LIT = (255, 247, 236)
FACET_MID = (214, 206, 198)
FACET_SHADE = (150, 142, 136)
# The peers: cream beads with a warm shade, and the rod between them.
BEAD = (250, 242, 232)
BEAD_SHADE = (170, 150, 132)
GLOW = (255, 132, 40)
INK = (246, 240, 232)
MUTED = (168, 150, 134)


def lerp(a, b, t):
    """The colour `t` of the way from `a` to `b` (both RGB tuples)."""
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def linear_fill(size, start, end, c0, c1):
    """An RGB image of `size` shaded from `c0` at point `start` to `c1` at point `end`.

    Computed on a small grid and scaled up: a shading gradient has no detail worth the cost of a
    full-resolution per-pixel loop."""
    w, h = size
    small = (max(2, w // 8), max(2, h // 8))
    img = Image.new("RGB", small)
    px = img.load()
    (sx, sy), (ex, ey) = start, end
    dx, dy = ex - sx, ey - sy
    length2 = dx * dx + dy * dy or 1.0
    for y in range(small[1]):
        for x in range(small[0]):
            fx, fy = x * w / small[0], y * h / small[1]
            t = ((fx - sx) * dx + (fy - sy) * dy) / length2
            px[x, y] = lerp(c0, c1, min(1.0, max(0.0, t)))
    return img.resize(size, Image.BICUBIC)


def radial_fill(size, centre, radius, c0, c1):
    """An RGB image of `size`: `c0` at `centre`, fading to `c1` at `radius` and beyond (a sphere's
    shading when the centre is put towards the light). Small grid, scaled up, as above."""
    w, h = size
    small = (max(2, w // 8), max(2, h // 8))
    img = Image.new("RGB", small)
    px = img.load()
    cx, cy = centre
    for y in range(small[1]):
        for x in range(small[0]):
            d = math.hypot(x * w / small[0] - cx, y * h / small[1] - cy) / radius
            px[x, y] = lerp(c0, c1, min(1.0, d))
    return img.resize(size, Image.BICUBIC)


def polygon_mask(size, points):
    """An 8-bit mask with the polygon `points` filled."""
    m = Image.new("L", size, 0)
    ImageDraw.Draw(m).polygon(points, fill=255)
    return m


def rounded_rect_mask(size, box, radius):
    """An 8-bit mask with the rounded rectangle `box` (x0, y0, x1, y1) filled."""
    m = Image.new("L", size, 0)
    ImageDraw.Draw(m).rounded_rectangle(box, radius=radius, fill=255)
    return m


def layer_of(fill, mask):
    """An RGBA layer: `fill` (an RGB image) where `mask` is set."""
    layer = Image.new("RGBA", fill.size, (0, 0, 0, 0))
    layer.paste(fill, (0, 0), mask)
    return layer


def soft_glow(size, centre, radius, colour, strength):
    """A blurred disc of `colour` as an RGBA layer."""
    g = Image.new("L", size, 0)
    cx, cy = centre
    ImageDraw.Draw(g).ellipse((cx - radius, cy - radius, cx + radius, cy + radius), fill=int(255 * strength))
    g = g.filter(ImageFilter.GaussianBlur(radius * 0.55))
    layer = Image.new("RGBA", size, colour + (0,))
    layer.putalpha(g)
    return layer


def rounded_triangle_mask(size, verts, radius):
    """The triangle `verts` with its corners rounded by `radius`, as a mask.

    Rounded by drawing a shrunken triangle with a thick round-jointed outline: the outline puts
    back what the shrinking took, except at the corners, which come out as arcs."""
    gx = sum(v[0] for v in verts) / 3
    gy = sum(v[1] for v in verts) / 3
    span = max(math.dist(verts[0], verts[1]), math.dist(verts[1], verts[2]), math.dist(verts[2], verts[0]))
    k = 1 - radius * 2.6 / span
    shrink = [(gx + (vx - gx) * k, gy + (vy - gy) * k) for vx, vy in verts]
    m = Image.new("L", size, 0)
    d = ImageDraw.Draw(m)
    d.polygon(shrink, fill=255)
    d.line(shrink + [shrink[0]], fill=255, width=int(radius * 2), joint="curve")
    for vx, vy in shrink:
        d.ellipse((vx - radius, vy - radius, vx + radius, vy + radius), fill=255)
    return m


def mark(side, background=None):
    """The mark, `side` px square (already downsampled), on transparency or on `background`."""
    S = side * SS
    size = (S, S)
    img = Image.new("RGBA", size, (background or (0, 0, 0)) + ((255,) if background else (0,)))

    def P(x, y):
        """A point given as fractions of the canvas."""
        return (x * S, y * S)

    # The set's front face (a charcoal bezel), and how far its depth shows (down and right).
    x0, y0, x1, y1 = 0.13, 0.14, 0.83, 0.60
    radius = 0.085 * S
    depth = (0.035 * S, 0.035 * S)
    # The screen, inset in the bezel.
    inset = 0.045
    sx0, sy0, sx1, sy1 = x0 + inset, y0 + inset, x1 - inset, y1 - inset
    screen_radius = radius - inset * S * 0.6

    # Floor shadow first, so everything else sits on it.
    shadow = Image.new("L", size, 0)
    ImageDraw.Draw(shadow).ellipse((*P(0.16, 0.86), *P(0.88, 0.96)), fill=150)
    shadow = shadow.filter(ImageFilter.GaussianBlur(S * 0.03))
    img.alpha_composite(Image.merge("RGBA", (*Image.new("RGB", size, (0, 0, 0)).split(), shadow)))

    # The stand: a neck from the set down to the middle peer, drawn before the set so the set's
    # depth covers its top.
    rod_y = 0.775
    beads = (0.30, 0.48, 0.66)
    neck = Image.new("L", size, 0)
    ImageDraw.Draw(neck).rectangle((*P(0.468, y1), *P(0.492, rod_y)), fill=255)
    img.alpha_composite(layer_of(linear_fill(size, P(0.468, 0), P(0.492, 0), BEZEL_LIGHT, BEZEL_SIDE_DARK), neck))

    # The set's depth: the front shape swept down and to the right, darker as it recedes. Drawn
    # as a stack of copies, which is how a rounded extrusion's side looks from the front.
    steps = 24
    for i in range(steps, 0, -1):
        t = i / steps
        dx, dy = depth[0] * t, depth[1] * t
        box = (x0 * S + dx, y0 * S + dy, x1 * S + dx, y1 * S + dy)
        colour = lerp(BEZEL_SIDE_LIGHT, BEZEL_SIDE_DARK, t)
        img.alpha_composite(layer_of(Image.new("RGB", size, colour), rounded_rect_mask(size, box, radius)))

    # The bezel's front: lit at the top left.
    front_box = (x0 * S, y0 * S, x1 * S, y1 * S)
    front = rounded_rect_mask(size, front_box, radius)
    img.alpha_composite(layer_of(linear_fill(size, P(x0, y0), P(x1, y1), BEZEL_LIGHT, BEZEL), front))
    # A thin light rim along the top and left edges, where the bezel meets the light.
    rim = rounded_rect_mask(size, front_box, radius)
    rim.paste(0, (0, 0), rounded_rect_mask(size, (front_box[0] + S * 0.005, front_box[1] + S * 0.005,
                                                  front_box[2], front_box[3]), radius))
    img.alpha_composite(layer_of(Image.new("RGB", size, (150, 140, 132)), rim.point(lambda v: v * 0.8)))

    # The screen: orange, lit at the top left, recessed (a dark lip along its top and left edges,
    # where the bezel shades it).
    screen_box = (sx0 * S, sy0 * S, sx1 * S, sy1 * S)
    screen = rounded_rect_mask(size, screen_box, screen_radius)
    img.alpha_composite(layer_of(linear_fill(size, P(sx0, sy0), P(sx1, sy1), ORANGE_HOT, ORANGE_DEEP), screen))
    lip = screen.copy()
    lip.paste(0, (0, 0), rounded_rect_mask(size, (screen_box[0] + S * 0.012, screen_box[1] + S * 0.012,
                                                  screen_box[2] + S * 0.02, screen_box[3] + S * 0.02),
                                           screen_radius))
    lip = lip.filter(ImageFilter.GaussianBlur(S * 0.006))
    lip.paste(0, (0, 0), screen.point(lambda v: 255 - v))
    img.alpha_composite(Image.merge("RGBA", (*Image.new("RGB", size, (90, 30, 0)).split(), lip.point(lambda v: v * 0.7))))
    # Gloss: a soft band across the upper part of the glass.
    gloss = Image.new("L", size, 0)
    ImageDraw.Draw(gloss).ellipse((*P(sx0 - 0.10, sy0 - 0.30), *P(sx1 + 0.05, sy0 + 0.13)), fill=60)
    gloss = gloss.filter(ImageFilter.GaussianBlur(S * 0.02))
    gloss.paste(0, (0, 0), screen.point(lambda v: 255 - v))
    img.alpha_composite(Image.merge("RGBA", (*Image.new("RGB", size, (255, 255, 255)).split(), gloss)))
    front = screen  # the play's cast shadow stays on the glass

    # The play pyramid: a rounded triangle cut into three facets meeting at a point set towards
    # the light, so the top facet is the broadest and brightest.
    cx, cy = 0.485, 0.39
    h = 0.27
    w = h * math.sqrt(3) / 2
    a, b, c = P(cx - w / 3, cy - h / 2), P(cx + 2 * w / 3, cy), P(cx - w / 3, cy + h / 2)
    apex = P(cx - w / 12, cy - h / 14)
    play = rounded_triangle_mask(size, (a, b, c), S * 0.022)
    # A soft shadow under the pyramid, cast to the bottom right on the screen.
    cast = Image.new("L", size, 0)
    cast.paste(play.filter(ImageFilter.GaussianBlur(S * 0.014)), (int(S * 0.014), int(S * 0.018)))
    cast = cast.point(lambda v: v * 0.45)
    cast.paste(0, (0, 0), front.point(lambda v: 255 - v))
    img.alpha_composite(Image.merge("RGBA", (*Image.new("RGB", size, (70, 24, 0)).split(), cast)))
    facets = [
        ((a, b, apex), P(cx - 0.05, cy - 0.12), P(cx + 0.10, cy), FACET_LIT, FACET_MID),
        ((a, apex, c), P(cx - 0.12, cy - 0.05), P(cx, cy + 0.10), FACET_MID, FACET_SHADE),
        ((apex, b, c), P(cx, cy), P(cx + 0.05, cy + 0.14), FACET_MID, FACET_SHADE),
    ]
    for points, start, end, c0, c1 in facets:
        m = polygon_mask(size, points)
        # Each facet stops at the rounded outline.
        clipped = Image.new("L", size, 0)
        clipped.paste(play, (0, 0), m)
        img.alpha_composite(layer_of(linear_fill(size, start, end, c0, c1), clipped))
    # Fine light ridges where the facets meet.
    ridges = Image.new("RGBA", size, (0, 0, 0, 0))
    rd = ImageDraw.Draw(ridges)
    rw = max(1, round(S * 0.004))
    for v, alpha in ((a, 200), (b, 150), (c, 110)):
        end = (apex[0] + (v[0] - apex[0]) * 0.9, apex[1] + (v[1] - apex[1]) * 0.9)
        rd.line([apex, end], fill=(255, 255, 255, alpha), width=rw)
    img.alpha_composite(ridges)

    # The peers: three beads on a rod, the foot of the stand.
    bead_r = 0.055 * S
    rod = Image.new("L", size, 0)
    ImageDraw.Draw(rod).rounded_rectangle((*P(beads[0], rod_y - 0.012), *P(beads[2], rod_y + 0.012)),
                                          radius=S * 0.012, fill=255)
    img.alpha_composite(layer_of(linear_fill(size, P(0.5, rod_y - 0.012), P(0.5, rod_y + 0.012),
                                             (236, 226, 214), BEAD_SHADE), rod))
    for bx in beads:
        bcx, bcy = P(bx, rod_y)
        m = Image.new("L", size, 0)
        ImageDraw.Draw(m).ellipse((bcx - bead_r, bcy - bead_r, bcx + bead_r, bcy + bead_r), fill=255)
        light = (bcx - bead_r * 0.35, bcy - bead_r * 0.40)
        img.alpha_composite(layer_of(radial_fill(size, light, bead_r * 1.5, BEAD, BEAD_SHADE), m))
        spec = Image.new("L", size, 0)
        sr = bead_r * 0.28
        ImageDraw.Draw(spec).ellipse((light[0] - sr, light[1] - sr * 0.8, light[0] + sr, light[1] + sr * 0.8), fill=200)
        spec = spec.filter(ImageFilter.GaussianBlur(sr * 0.5))
        img.alpha_composite(Image.merge("RGBA", (*Image.new("RGB", size, (255, 255, 255)).split(), spec)))

    return img.resize((side, side), Image.LANCZOS)


def logo_master(path, side=1254):
    """The square icon master. A flat tile: the launcher paints `iconColor` behind it, and
    `tools/mkicons.py` samples the corner for that colour and measures anything off the tile
    colour as the logo's ink."""
    img = Image.new("RGBA", (side, side), BG + (255,))
    # A warm glow behind the set. Kept out of `mark()`, whose square canvas would clip it into a
    # visible box wherever the mark is placed on a larger background.
    img.alpha_composite(soft_glow((side, side), (side * 0.48, side * 0.40), side * 0.27, GLOW, 0.30))
    img.alpha_composite(mark(side))
    img.convert("RGB").save(path)


def splash_master(path, w=1920, h=1080):
    """The 1920x1080 launch splash: the mark, the wordmark and a one-line description."""
    img = Image.new("RGBA", (w, h), BG + (255,))
    img = Image.alpha_composite(img, soft_glow((w, h), (w / 2, h * 0.34), 300, GLOW, 0.16))
    m = mark(430)
    img.alpha_composite(m, ((w - m.width) // 2, int(h * 0.38 - m.height / 2) - 30))

    bold = ImageFont.truetype(str(ROOT / "pkg/appfont-bold.ttf"), 96 * SS)
    reg = ImageFont.truetype(str(ROOT / "pkg/appfont.ttf"), 30 * SS)
    text = Image.new("RGBA", (w * SS, h * SS), (0, 0, 0, 0))
    td = ImageDraw.Draw(text)
    word_y = int(h * 0.38 + 170) * SS
    first, second = "Native ", "PeerTube"
    wa = td.textlength(first, font=bold)
    wb = td.textlength(second, font=bold)
    x = (w * SS - (wa + wb)) / 2
    td.text((x, word_y), first, font=bold, fill=INK)
    # "PeerTube" carries the screen's orange.
    smask = Image.new("L", text.size, 0)
    ImageDraw.Draw(smask).text((x + wa, word_y), second, font=bold, fill=255)
    sbox = smask.getbbox()
    if sbox:
        grad = linear_fill((sbox[2] - sbox[0], sbox[3] - sbox[1]), (0, 0), (sbox[2] - sbox[0], 0), ORANGE_HOT, ORANGE)
        text.paste(grad, sbox[:2], smask.crop(sbox))
    spaced = " ".join("A NATIVE PEERTUBE CLIENT FOR LG TVS")
    wt = td.textlength(spaced, font=reg)
    td.text(((w * SS - wt) / 2, word_y + 150 * SS), spaced, font=reg, fill=MUTED)
    img = Image.alpha_composite(img, text.resize((w, h), Image.LANCZOS))
    img.convert("RGB").save(path)


def main():
    out = ROOT / "assets"
    logo_master(out / "logo-master.png")
    splash_master(out / "splash-master.png")
    print("wrote", out / "logo-master.png", "and", out / "splash-master.png")
    return 0


if __name__ == "__main__":
    sys.exit(main())
