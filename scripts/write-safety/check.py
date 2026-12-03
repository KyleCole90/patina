#!/usr/bin/env python3
"""Flag a `Fallback(...)` reachable after a write in the same function.

A Fallback proxies the request to Rails, which then redoes every write Rust
already made. After the first write a handler must answer itself; an error
there returns `Fallback::AFTER_WRITE`, which `proxy::forward_parts` turns
into a 500 instead of proxying.

Heuristic, per Rust fn (brace-tracked): the first line that writes (SQL
INSERT/UPDATE/DELETE, a job enqueue, or a call to a db write helper) arms
the function; any later line naming `Fallback("...")` is reported. A line
opts out with `// write-safety: <why>` (on it or just above it): on a
write, when Rails' rerun of it is a no-op (an idempotent lazy write); on a
fallback, when no write precedes it on any path. A comment line
`// write-safety-reset: <why>` starts a branch no earlier write reaches
(another match arm, say): the function is unarmed again.

  check.py [root]        print each flag; exit 1 when anything is flagged

Limits: per function only (a callee that falls back after its caller
wrote is missed), and textual order stands in for control flow.
"""
import re, sys, pathlib

WRITE = re.compile(
    r'"\s*(INSERT\s+INTO|UPDATE\s+\w+\s+SET|DELETE\s+FROM)'
    r'|\bINSERT INTO\b|\bDELETE FROM\b'
    r'|canvas_jobs::\w+::(enqueue|progress_process_job|create)\b|\benqueue(_ruby)?\('
    r'|::(insert|create|update|delete|destroy|save|upsert|touch|record|write|soft_delete|mark|set)_(?!\w*_env\()\w*\(',
    re.I)
# Lazy writes Rails' rerun finds done and skips (`lti_context_id ||= ...`).
IDEMPOTENT = re.compile(r'::set_\w*lti_context_id\(|::set_lti_1_1_id\(')
FALLBACK = re.compile(r'Fallback\("[^"]*"\)|Fallback::\w+\b')
FN = re.compile(r'^\s*(pub(\([^)]*\))?\s+)?(async\s+)?fn\s+(\w+)')
OK = 'write-safety:'
RESET = 'write-safety-reset:'

STR = re.compile(r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])\'')
TX = re.compile(r'&mut \*?\w*tx\b|\(tx\b|\btx\.')

def scan(path):
    """(line, fn, write line, fallback) for each flagged fallback in `path`.

    Writes through a transaction (`&mut tx`) arm the function only at its
    `.commit()`: a fallback before that drops the transaction, rolling the
    writes back.
    """
    out = []
    lines = path.read_text(errors='replace').splitlines()
    fn = None; indent = 0; depth = 0; armed = None; started = False; pending_tx = None
    for i, line in enumerate(lines, 1):
        if line.lstrip().startswith('//'):
            if RESET in line:
                armed, pending_tx = None, None
            continue
        code = STR.sub('""', line.split(' //')[0])
        m = FN.match(line)
        ind = len(line) - len(line.lstrip())
        if m and (fn is None or ind <= indent):
            fn, indent, depth, armed, started, pending_tx = m.group(4), ind, 0, None, False, None
        if fn is None:
            continue
        if armed is None:
            if OK in line or OK in lines[i - 2] or IDEMPOTENT.search(line):
                pass  # a write the author marked safe to redo (idempotent)
            elif WRITE.search(line):
                if TX.search(line) or TX.search(lines[i] if i < len(lines) else ''):
                    pending_tx = pending_tx or i
                else:
                    armed = i
            elif pending_tx and '.commit()' in code:
                armed = pending_tx
        elif OK not in line and OK not in lines[i - 2]:
            for f in FALLBACK.findall(line):
                if f not in ('Fallback::AFTER_WRITE', 'Fallback::after_write'):
                    out.append((i, fn, armed, f))
        depth += code.count('{') - code.count('}')
        if '{' in code:
            started = True
        if started and depth <= 0:
            fn = None
        elif not started and code.rstrip().endswith(';'):
            fn = None  # a declaration without a body
    return out

def main():
    args = [a for a in sys.argv[1:] if not a.startswith('--')]
    root = pathlib.Path(args[0] if args else pathlib.Path(__file__).resolve().parents[2] / 'crates' / 'web' / 'src')
    n = 0
    for p in sorted(root.rglob('*.rs')):
        for i, fn, armed, f in scan(p):
            n += 1
            print(f'{p}:{i}: {f} after write at line {armed} in fn {fn}')
    print(f'{n} fallback(s) after a write', file=sys.stderr)
    sys.exit(1 if n else 0)

main()
