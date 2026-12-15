"""Compare launch HTML dumped by timeparse/diff.py with DUMP=<dir>.

Two Rails launches vary in their form id, OAuth nonce and signature. The
generic normalizer already rewrote the prefix of the nonce input's value.
Keep the other launch parameters and the links between form and iframe.
"""
import re
import sys
from pathlib import Path


def normalized(path):
    text = path.read_text()
    form = re.search(r'"LTI_TOOL_FORM_ID":"(\d+)"', text)
    if form:
        for prefix in ('"LTI_TOOL_FORM_ID":"', 'tool_content_', 'tool_form_'):
            text = text.replace(prefix + form[1] + '"', prefix + 'ID"')
    return re.sub(
        r'(<input type="hidden" name="oauth_(?:nonce|signature)" id="oauth_(?:nonce U"|signature" value="))[^"]*"',
        r'\1RANDOM"', text,
    )


different = []
for rails in sorted(Path(sys.argv[1]).glob("*.rails")):
    if normalized(rails) != normalized(rails.with_suffix(".rust")):
        different.append(rails.stem)
    else:
        print("Random fields only", rails.stem)
if different:
    sys.exit("Differences remain in " + ", ".join(different))
