"""Compare the alternating Rails and Rust requests captured by audit_ddb.py."""
import json
import re
import sys

uuid = re.compile(r'(?<=-)[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}(?=-#\d+$)')


def requests(path):
    with open(path) as log:
        for line in log:
            if not line.startswith('{'):
                continue
            body = json.loads(line)
            if 'Item' in body:
                mutation = body['Item']['mutation_id']
                mutation['S'], count = uuid.subn('<request>', mutation['S'])
                assert count == 1, mutation
            yield body


if __name__ == '__main__':
    calls = list(requests(sys.argv[1]))
    pairs = list(zip(calls[::2], calls[1::2], strict=True))
    assert pairs and any('Item' in rails for rails, _ in pairs)
    for rails, rust in pairs:
        assert rails == rust, (rails, rust)
    print(f'{len(pairs)} DynamoDB request pairs matched')
