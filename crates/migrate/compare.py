"""Compare two isolated migrations, including Rails metadata and sequences."""
import difflib
from datetime import datetime
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts'))
import gate_db


UUID = r'[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}'
TOKENS = {
    'pseudonyms': {'password_salt': r'[\w-]{20}', 'perishable_token': r'[\w-]{20}',
                   'persistence_token': r'[a-f0-9]{128}', 'single_access_token': r'[\w-]{20}',
                   'crypted_password': r'4000\$8\$1\$[a-f0-9]{64}\$[a-f0-9]{64}'},
    'users': {'uuid': r'[a-zA-Z0-9]{40}', 'lti_id': UUID},
    'communication_channels': {'confirmation_code': r'[a-zA-Z0-9]{25}'},
    'attachments': {'uuid': r'[a-zA-Z0-9]{40}'},
    'submissions': {'anonymous_id': r'[a-zA-Z0-9]{5}', 'lti_id': UUID},
}


def normalize(table, row, submissions):
    for name, pattern in TOKENS.get(table, {}).items():
        if row[name] != r'\N':
            assert re.fullmatch(pattern, row[name]), (table, name)
            row[name] = '<' + name + '>'
    if table == 'settings' and row['name'] == 'installation_uuid':
        assert re.fullmatch(UUID, row['value'])
        row['value'] = '<uuid>'
    if table == 'authentication_providers':
        row['settings'] = re.sub('_' + UUID, '_<uuid>', row['settings'])
    if table == 'attachments' and row['display_name'].startswith('instructure_data_fixup/'):
        datetime.fromisoformat(row['modified_at'])
        row['modified_at'] = '<timestamp>'
    if table == 'delayed_jobs':
        delta = datetime.fromisoformat(row['run_at']) - datetime.fromisoformat(row['created_at'])
        expected = 90 * 86400 if row['tag'].endswith('#delete_audit_attachment') else (
            15 if row['tag'] == 'Course#clear_todo_list_cache' else 0)
        assert abs(delta.total_seconds() - expected) < 3, (row['tag'], delta)
        row['run_at'] = str(expected)
        if row['tag'] == 'Account#clear_downstream_caches':
            row['handler'], count = re.subn(r':xlog_location: [0-9A-F]+/[0-9A-F]+(?=\\n)',
                                            ':xlog_location: <lsn>', row['handler'])
            assert count == 1
        row['handler'] = re.sub(r'(  time: |\\n- )\d{10}(?=\\n)', r'\1<time>', row['handler'])
    if table == 'progresses':
        row['tag'] = re.sub(r'/time/\d{10}/', '/time/<time>/', row['tag'])
    if table.startswith('versions_') and row['versionable_type'] == 'Submission':
        source = submissions[row['versionable_id']]
        for field in ['anonymous_id', 'lti_id']:
            actual = field + ': ' + source[field]
            assert actual in row['yaml']
            row['yaml'] = row['yaml'].replace(actual, field + ': <token>')
        row['yaml'] = re.sub(r'\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+ Z', '<time>', row['yaml'])


def snapshot(database):
    schema = gate_db.pg_dump(database, '--schema-only')
    # pg_dump generates a random psql restriction key per invocation.
    schema = re.sub(r'^\\(un)?restrict .*$', '', schema, flags=re.M)
    data = gate_db.pg_dump(database, '--data-only')
    result = schema.splitlines()
    tables = gate_db.tables(data)
    header, rows = tables.get('submissions', ('', []))
    submissions = {r['id']: r for r in (dict(zip(header.split(', '), line.split('\t'))) for line in rows)}
    for table, (header, rows) in sorted(tables.items()):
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
            record = dict(zip(columns, values, strict=True))
            normalize(table, record, submissions)
            values = list(record.values())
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
