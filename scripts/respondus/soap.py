"""Build requests the way the spec's soap4r RPC driver does."""
from xml.sax.saxutils import escape


def esc(v):
    return escape(v, {'"': "&quot;", "'": "&apos;"})


def envelope(method, params, refs=()):
    """params: list of (name, value); value None sends xsi:nil, a
    (type, text) tuple sends that xsi:type with raw text, ("href", id) points
    at refs: soap4r's multi-ref (name, id, text) elements after the call."""
    lines = []
    for n, v in params:
        if v is None:
            lines.append(f'      <{n} xsi:nil="true"></{n}>')
        elif isinstance(v, tuple) and v[0] == "href":
            lines.append(f'      <{n} href="#{v[1]}"></{n}>')
        elif isinstance(v, tuple):
            t, text = v
            ty = f' xsi:type="{t}"' if t else ""
            lines.append(f'      <{n}{ty}>{text}</{n}>')
        else:
            lines.append(f'      <{n} xsi:type="xsd:string">{esc(v)}</{n}>')
    body = "\n".join(lines)
    return ('<?xml version="1.0" encoding="utf-8" ?>\n'
            '<env:Envelope xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"\n'
            '    xmlns:xsd="http://www.w3.org/2001/XMLSchema"\n'
            '    xmlns:env="http://schemas.xmlsoap.org/soap/envelope/">\n'
            '  <env:Body>\n'
            f'    <n1:{method} env:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"\n'
            '        xmlns:n1="urn:RespondusAPI">\n'
            f'{body}\n'
            f'    </n1:{method}>\n'
            + "".join(f'    <{n} env:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"\n'
                      f'        xsi:type="xsd:string"\n        id="{i}">{esc(t)}</{n}>\n' for n, i, t in refs) +
            '  </env:Body>\n'
            '</env:Envelope>')
