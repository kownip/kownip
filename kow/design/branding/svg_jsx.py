"""Turn an SVG fragment (the inside of an <svg>) into JSX lines for a React component.

An id written `@@name` becomes `${uid}-name`, so that two copies of the logo on one page never share an id.
"""
import re
from xml.etree import ElementTree as ET

NS = "{http://www.w3.org/2000/svg}"


def _camel(name):
    return re.sub(r"-([a-z])", lambda m: m.group(1).upper(), name)


def _value(text):
    if "@@" in text:
        return "{`" + text.replace("@@", "${uid}-") + "`}"
    return '"' + text + '"'


def _style(text):
    pairs = [p.split(":", 1) for p in text.split(";") if p.strip()]
    return "{{ " + ", ".join(f"{_camel(k.strip())}: '{v.strip()}'" for k, v in pairs) + " }}"


def _node(el, pad):
    tag = el.tag.removeprefix(NS)
    attrs = "".join(
        f" style={_style(v)}" if k == "style" else f" {_camel(k)}={_value(v)}" for k, v in el.attrib.items()
    )
    if len(el):
        inner = "\n".join(_node(c, pad + "  ") for c in el)
        return f"{pad}<{tag}{attrs}>\n{inner}\n{pad}</{tag}>"
    if el.text:
        return f"{pad}<{tag}{attrs}>{el.text}</{tag}>"
    return f"{pad}<{tag}{attrs} />"


def svg_to_jsx(body, pad):
    root = ET.fromstring(f'<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>')
    return "\n".join(_node(c, pad) for c in root)
