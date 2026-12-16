# Builds watch-together-kownip.html from template.html: inlines kownip's real stylesheet (tokens, glass theme, schemes,
# base, materials, controls, fields, tabs, pill, setting list, avatar), its fonts, its icons and local backdrops.
import base64, re, subprocess, sys, pathlib

HERE = pathlib.Path(__file__).parent
KOW = pathlib.Path('/Users/littlerandom/.worktrees/kownip-server/t3-1c16bf58-24ce5c1392c41b49/kow')
SH = KOW / 'packages/shared/src'

css_files = ['tokens/kow.css', 'tokens/themes/glass.css', 'tokens/schemes.css', 'styles/base.css',
             'materials/materials.css', 'styles/controls.css', 'components/Fields.css', 'components/Tabs.css',
             'components/Pill.css', 'components/SettingList.css', 'components/Avatar.css']
css = '\n'.join((SH / f).read_text() for f in css_files)

css = re.sub(r'(\d+(?:\.\d+)?)vh\b', lambda m: f'{float(m.group(1))*9:g}px', css)

def b64(p, mime):
    return f"data:{mime};base64," + base64.b64encode(pathlib.Path(p).read_bytes()).decode()

css = css.replace("url('../assets/fonts/inter-latin-wght-normal.woff2')", f"url('{b64(SH/'assets/fonts/inter-latin-wght-normal.woff2','font/woff2')}')")
css = css.replace("url('../assets/fonts/open-sauce-sans-bold-latin.woff2')", f"url('{b64(SH/'assets/fonts/open-sauce-sans-bold-latin.woff2','font/woff2')}')")
# The real top bar's rules (HomePage.css lines for .hm-bar, nav and tools).
home = (KOW / 'apps/app/src/home/HomePage.css').read_text().splitlines()
css += '\n' + '\n'.join(l for l in home if re.match(r'^\.hm-(bar|nav|tools|brand)', l))

def jsx_to_svg(body):
    body = re.sub(r'\b(fillRule|clipRule|strokeWidth|strokeLinecap|strokeLinejoin|fillOpacity|stopColor|stopOpacity)=',
                  lambda m: re.sub(r'([A-Z])', lambda c: '-' + c.group(1).lower(), m.group(1)) + '=', body)
    body = body.replace('className=', 'class=')
    body = re.sub(r'=\{(\d+(?:\.\d+)?)\}', r'="\1"', body)
    return body

def icon(name):
    src = (SH / f'icons/{name}.tsx').read_text()
    m = re.search(r'<Icon[^>]*>(.*?)</Icon>', src, re.S)
    if not m:
        sys.exit(f'no Icon body in {name}')
    vb = re.search(r'<Icon[^>]*viewBox="([^"]+)"', src)
    return (f'<svg class="ic" viewBox="{vb.group(1) if vb else "0 0 20 20"}" fill="none" stroke="currentColor" stroke-width="1.5" '
            f'stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">{jsx_to_svg(m.group(1))}</svg>')

def img(name):
    out = HERE / f'img/{name}-s.jpg'
    if not out.exists():
        subprocess.run(['sips', '-Z', '900', '-s', 'format', 'jpeg', '-s', 'formatOptions', '62', str(HERE / f'img/{name}.jpg'), '--out', str(out)], check=True, capture_output=True)
    return b64(out, 'image/jpeg')

name_svg = (SH / 'icons/KownipName.tsx').read_text()
name_svg = re.search(r'(<svg.*?</svg>)', name_svg, re.S).group(1)
name_svg = name_svg.replace('{...props}', 'class="wtx-word"').replace("{`${uid}-g1`}", '"kn-g1"').replace("{`url(#${uid}-g1)`}", '"url(#kn-g1)"')
name_svg = re.sub(r"style=\{\{ stopColor: '([^']+)' \}\}", r'style="stop-color: \1"', name_svg)

SRC = sys.argv[1] if len(sys.argv) > 1 else 'template.html'
OUT = sys.argv[2] if len(sys.argv) > 2 else 'watch-together-kownip.html'
tpl = (HERE / SRC).read_text()
tpl = tpl.replace('/*KOWCSS*/', css).replace('{{wordmark}}', name_svg)
tpl = re.sub(r'\{\{ic:(\w+)\}\}', lambda m: icon(m.group(1)), tpl)
names = sorted(set(re.findall(r'\{\{img:(\w+)\}\}', tpl)))
tpl = re.sub(r'url\(\{\{img:(\w+)\}\}\)', r'var(--img-\1)', tpl)
tpl = tpl.replace('</style>', ':root {' + ''.join(f"--img-{n}: url({img(n)});" for n in names) + '}\n</style>', 1)
(HERE / OUT).write_text(tpl)
print('ok', len(tpl))
