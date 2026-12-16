"""Fail on missing or stale migration metadata, including the 20-digit test version."""
import re
from pathlib import Path

here = Path(__file__).resolve().parent
sources = []
for source in (here.parents[2] / 'db/migrate').glob('*.rb'):
    ruby = source.read_text()
    version = source.name.split('_')[0]
    tag = re.search(r'^  tag :(\w+)', ruby, re.M)[1]
    name = re.search(r'^class (\w+) < ActiveRecord', ruby, re.M)[1]
    atomic = 'direct' if 'disable_ddl_transaction!' in ruby else 'atomic'
    sources.append((version, tag, atomic, name))
sources.sort(key=lambda m: (m[1] != 'predeploy', int(m[0])))
catalog = [tuple(line.split()[2:]) for line in (here / 'sql/migrations.sql').read_text().splitlines()
           if line.startswith('-- migration ')]
if catalog != sources:
    for item in sorted(set(catalog) ^ set(sources)):
        print(' '.join(item))
    raise SystemExit('Migration catalog differs from Rails in metadata or order')
print(f'{len(catalog)} migrations match Rails versions, ordering, tags and transaction flags')
