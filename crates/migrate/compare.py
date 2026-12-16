"""Compare two isolated migrations, including Rails metadata and sequences."""
import difflib
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts'))
import gate_db


def snapshot(database):
    schema = gate_db.pg_dump(database, '--schema-only')
    # pg_dump generates a random psql restriction key per invocation.
    schema = re.sub(r'^\\(un)?restrict .*$', '', schema, flags=re.M)
    data = gate_db.pg_dump(database, '--data-only')
    result = schema.splitlines()
    for table, (header, rows) in sorted(gate_db.tables(data).items()):
        columns = header.split(', ')
        normalized = []
        for row in rows:
            values = row.split('\t')
            if table in ('accounts', 'courses'):
                uuid = values[columns.index('uuid')]
                assert re.fullmatch('[a-zA-Z0-9]{40}', uuid), uuid
                if table == 'accounts':
                    assert values[columns.index('lti_guid')] == uuid + ':canvas-lms'
                values = [v.replace(uuid, '<uuid>') for v in values]
            for index, name in enumerate(columns):
                if name in ('created_at', 'updated_at') and values[index] != r'\N':
                    assert re.fullmatch(r'\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(\.\d+)?', values[index])
                    values[index] = '<timestamp>'
            normalized.append(table + '\t' + '\t'.join(values))
        result.extend(sorted(normalized))
    result.extend(sorted(re.findall('^SELECT pg_catalog.setval.*$', data, re.M)))
    return result


if __name__ == '__main__':
    left, right = map(snapshot, sys.argv[1:])
    print('\n'.join(difflib.unified_diff(left, right, lineterm='')))
    sys.exit(left != right)
