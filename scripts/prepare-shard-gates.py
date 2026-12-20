#!/usr/bin/env python3
"""Prepare checkpoint copies before setup.sh. Pass the directory containing sh-{fc,qd,lti}."""
import argparse
import subprocess
from pathlib import Path

# Only normalize quotes that Psych would actually emit for this UUID.
MASK = r'''
def mask_yaml_uuid(match):
    quoted = bool(match[2])
    if quoted != bool(re.match(r"^0[0-7]*[89]", match[3])):
        return match[0]
    return match[1] + "<uuid>"

'''


def prepare(root):
    fc = root / "sh-fc/p4_two_server_domains.py"
    text = fc.read_text()
    if "def mask_yaml_uuid(" not in text:
        old = r'(lti_(?:context_)?id: )'
        start = text.index(old)
        end = text.index('",', start)
        pattern = old + "(')?(" + text[start + len(old):end] + ")(?(2)')"
        text = text[:start] + pattern + text[end:]
        text = text.replace(r'r"\1<uuid>"', "mask_yaml_uuid", 1)
        text = text.replace("def normalize_tables(", MASK + "def normalize_tables(", 1)
        if "mask_yaml_uuid," not in text:
            raise ValueError("unrecognized fc mask")
        compile(text, str(fc), "exec")
        fc.write_text(text)

    # The checkout is mounted read-only. Docker cannot create nested
    # volume mountpoints there, even when the volumes already exist.
    for area in ("fc", "qd", "lti"):
        setup = root / f"sh-{area}/setup.sh"
        text = setup.read_text()
        mounts = 'mkdir -p "$WT/config/credentials" "$WT/config/locales/generated" "$WT/public/dist" "$N/tmp/files"'
        if mounts not in text:
            offset = text.index('mkdir -p "$N/tmp/cache"')
            setup.write_text(text[:offset] + mounts + "\n" + text[offset:])

    qd = root / "sh-qd/setup.sh"
    text = qd.read_text()
    if "canvas-lms_bundler:" not in text:
        volumes = [line for line in (qd.parent / "start_rails.sh").read_text().splitlines()
                   if "-v canvas-lms_" in line]
        if len(volumes) < 2:
            raise ValueError("missing Rails volumes")
        offset = text.index('  -v "$WT:/usr/src/app')
        text = text[:offset] + "\n".join(volumes) + "\n" + text[offset:]
    # As in start_rails.sh, Rails writes cache_store.yml.cached and
    # creates config/outgoing_mail at boot in the disposable checkout.
    text = text.replace('$WT:/usr/src/app:ro"', '$WT:/usr/src/app"')
    qd.write_text(text)

    tmp = root / "sh-lti/tmp"
    tmp.mkdir(exist_ok=True)
    # The public key registered in Rails must match the key signing the launch.
    subprocess.run(["node", "-e", """
        const crypto = require('node:crypto'), fs = require('node:fs');
        const file = 'tool_priv.pem';
        if (!fs.existsSync(file)) {
            const {privateKey} = crypto.generateKeyPairSync('rsa', {modulusLength: 2048});
            fs.writeFileSync(file, privateKey.export({type:'pkcs1', format:'pem'}), {mode:0o600});
        }
        const key = crypto.createPublicKey(fs.readFileSync(file)).export({format:'jwk'});
        fs.writeFileSync('tool_jwk.json', JSON.stringify({...key, kid:'w31-tool-key', alg:'RS256', use:'sig'}));
    """], cwd=tmp, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    prepare(parser.parse_args().root)
