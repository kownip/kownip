# Renders the Watch Together theatre's velvet: a left drape (gathered at a tie-back) and a valance with swags.
# Grey with alpha, so the page tints it to the colour scheme. A height field of pleats, lit like velvet:
# diffuse light from the screen side, a bright rim where the fabric turns away (velvet's sheen), dark valleys.
import sys
import numpy as np
from PIL import Image

rng = np.random.default_rng(11)

def smooth_noise(n, scale, seed):
    r = np.random.default_rng(seed)
    pts = r.normal(size=int(n / scale) + 3)
    x = np.arange(n) / scale
    i = np.floor(x).astype(int)
    f = x - i
    f = f * f * (3 - 2 * f)
    return pts[i] * (1 - f) + pts[i + 1] * f

def shade(h, s_light, scale=1.0, light=(0.55, -0.25, 0.8)):
    k = np.exp(-0.5 * (np.arange(-6, 7) / 2.2) ** 2); k /= k.sum()
    h = np.apply_along_axis(lambda r: np.convolve(r, k, 'same'), 1, h)
    h = np.apply_along_axis(lambda c: np.convolve(c, k, 'same'), 0, h)
    hy, hx = np.gradient(h)
    n = np.dstack([-hx * scale, -hy * scale, np.ones_like(h)])
    n /= np.linalg.norm(n, axis=2, keepdims=True)
    L = np.array(light); L = L / np.linalg.norm(L)
    diffuse = np.clip((n * L).sum(2), 0, 1)
    facing = n[..., 2]
    rim = (1 - facing) ** 1.2                    # velvet: bright where the pile turns away from the eye
    hn = (h - h.min()) / (np.ptp(h) + 1e-9)
    ao = 0.35 + 0.65 * hn ** 0.8                 # valleys are dark
    c = (0.03 + 0.62 * diffuse * ao) * s_light + 0.30 * rim * s_light * (0.4 + 0.6 * diffuse)
    return c

def nap(shape, seed):
    r = np.random.default_rng(seed)
    g = r.normal(0, 1, shape)
    # vertical streaks of the pile
    k = np.ones(9) / 9
    g = np.apply_along_axis(lambda c: np.convolve(c, k, 'same'), 0, g)
    return g * 0.035

def drape(W, H, edge_top, edge_tie, edge_bot, y_tie, pleats, seed, out):
    y = np.arange(H)[:, None] / H
    x = np.arange(W)[None, :].astype(float)
    # inner edge of the fabric along the height: straight down, pulled in to the tie-back, flaring to the floor
    up = y < y_tie
    t_up = np.clip(y / y_tie, 0, 1)
    e_up = edge_top + (edge_tie - edge_top) * (t_up ** 1.8)
    t_dn = np.clip((y - y_tie) / (1 - y_tie), 0, 1)
    e_dn = edge_tie + (edge_bot - edge_tie) * (np.sin(t_dn * np.pi / 2) ** 0.9)
    edge = np.where(up, e_up, e_dn) * W
    s = x / edge                                          # 0 at the outer edge, 1 at the inner edge
    # pleats: uneven widths and depths, a little sway down the length
    sway = 0.012 * smooth_noise(H, H / 5, seed)[:, None]
    ph = (s + sway) * pleats
    jitter = smooth_noise(W * 4, 40, seed + 1)
    idx = np.clip((ph * 40).astype(int), 0, len(jitter) - 1)
    ph = ph + 0.18 * jitter[idx]
    amp_i = 0.75 + 0.5 * np.abs(smooth_noise(pleats * 8 + 8, 3, seed + 2))
    amp = amp_i[np.clip((ph * 8).astype(int), 0, len(amp_i) - 1)]
    bunch = 1 + 0.9 * np.exp(-((y - y_tie) / 0.07) ** 2)  # fabric bunches at the tie-back
    h = (np.cos(2 * np.pi * ph) + 0.28 * np.cos(4 * np.pi * ph + 1.3)) * amp * bunch
    px_per_pleat = edge / pleats
    h = h * px_per_pleat * 0.30                           # height in pixels, so steeper where pleats are tight
    s_light = (0.28 + 0.72 * np.clip(s, 0, 1) ** 1.4)     # the screen lights the inner side
    v = 0.55 + 0.45 * np.clip(y / 0.12, 0, 1)            # dark under the valance
    v *= 1 - 0.55 * np.clip((y - 0.82) / 0.18, 0, 1)      # dark toward the floor
    c = shade(h, s_light) * v + nap((H, W), seed + 3)
    # tie-back rope: a twisted cylinder across the gather
    ry = y_tie * H
    xr0, xr1 = edge_tie * W * 0.28, edge_tie * W + 14
    yy = np.arange(H)[:, None]
    xx = np.arange(W)[None, :]
    sag = 10 * np.sin(np.clip((xx - xr0) / (xr1 - xr0), 0, 1) * np.pi)
    d = (yy - (ry + sag)) / 11.0
    on = (np.abs(d) < 1) & (xx > xr0) & (xx < xr1)
    cyl = np.sqrt(np.clip(1 - d ** 2, 0, 1))
    twist = 0.65 + 0.35 * np.cos((xx * 0.55 + yy * 0.9))
    rope = 0.18 + 0.6 * cyl * twist
    c = np.where(on, rope, c)
    # alpha: the fabric, soft over a pixel and a half at the edge
    a = np.clip((edge - x) / 1.5, 0, 1)
    a = np.maximum(a, on.astype(float))
    g = np.clip(c, 0, 1)
    rgba = np.dstack([g, g, g, a])
    Image.fromarray((rgba * 255).astype(np.uint8), 'RGBA').save(out)

def valance(W, H, swags, pleats, seed, out):
    y = np.arange(H)[:, None].astype(float)
    x = np.arange(W)[None, :].astype(float)
    f = (x / W * swags) % 1
    bottom = H * (0.58 + 0.36 * np.sin(np.pi * f))         # each swag hangs lowest in its middle
    t = y / bottom                                         # 0 at the top, 1 at the swag's hem
    ph = x / W * pleats + 0.15 * smooth_noise(W, 60, seed)[None, :]
    straight = np.cos(2 * np.pi * ph) * (W / pleats) * 0.28
    # in the swag the fabric folds along curves that follow the hem
    folds = np.cos(2 * np.pi * t * 3.2) * 7 * np.clip((t - 0.35) / 0.65, 0, 1)
    h = straight * (1 - 0.7 * np.clip((t - 0.4) / 0.6, 0, 1)) + folds
    s_light = 0.55 + 0.45 * np.clip(t, 0, 1)
    v = 0.45 + 0.55 * np.clip(y / (H * 0.25), 0, 1)
    c = shade(h, s_light, light=(0.1, -0.7, 0.7)) * v + nap((H, W), seed + 5)
    a = np.clip((bottom - y) / 1.5, 0, 1)
    g = np.clip(c, 0, 1)
    Image.fromarray((np.dstack([g, g, g, a]) * 255).astype(np.uint8), 'RGBA').save(out)

if __name__ == '__main__':
    d = sys.argv[1]
    drape(420, 2000, 0.98, 0.42, 0.62, 0.52, 9, 9, f'{d}/curtain-left-open.png')
    valance(2880, 300, 10, 90, 21, f'{d}/valance.png')
    print('ok')
