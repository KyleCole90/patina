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

Calls into same-crate functions are followed one level: a call to a
function that writes arms the caller, and a call after the caller's first
write to a function that names a `Fallback` is flagged. Only names defined
once in the crate are followed (a shared name could be any of them), and a
`// write-safety:` annotation on the callee's write or fallback line covers
its callers too.

  check.py --direct      the per-function check alone (no callees)

Limits: one level of calls, and textual order stands in for control flow.
"""
import os, re, sys, pathlib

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

def functions(path):
    """[(fn name, [(line no, line)])] for each fn body in `path`."""
    out = []
    lines = path.read_text(errors='replace').splitlines()
    fn = None; indent = 0; depth = 0; started = False; body = []
    for i, line in enumerate(lines, 1):
        code = STR.sub('""', line.split(' //')[0]) if not line.lstrip().startswith('//') else ''
        m = FN.match(line)
        ind = len(line) - len(line.lstrip())
        if m and (fn is None or ind <= indent):
            if fn is not None and started:
                out.append((fn, body))
            fn, indent, depth, started, body = m.group(4), ind, 0, False, []
        if fn is None:
            continue
        body.append((i, line))
        depth += code.count('{') - code.count('}')
        if '{' in code:
            started = True
        if started and depth <= 0:
            out.append((fn, body)); fn = None
        elif not started and code.rstrip().endswith(';'):
            fn = None  # a declaration without a body
    return out

def summaries(paths):
    """fn name -> (writes, falls back) for names defined once in the crate."""
    seen = {}
    for p in paths:
        lines = p.read_text(errors='replace').splitlines()
        for fn, body in functions(p):
            writes = falls = False
            for i, line in body:
                if line.lstrip().startswith('//'):
                    continue
                ok = OK in line or OK in lines[i - 2]
                if not ok and WRITE.search(line) and not IDEMPOTENT.search(line):
                    writes = True
                if not ok and any(f not in AW for f in FALLBACK.findall(line)):
                    falls = True
            seen.setdefault(fn, []).append((writes, falls))
    return {k: v[0] for k, v in seen.items() if len(v) == 1 and k not in COMMON}

AW = ('Fallback::AFTER_WRITE', 'Fallback::after_write')
# method names std types share: a call `.get(` is never the crate's `fn get`
COMMON = {'new', 'get', 'set', 'insert', 'remove', 'push', 'len', 'from', 'into', 'map', 'clone', 'default',
          'parse', 'find', 'contains', 'with', 'call', 'run', 'send', 'take', 'build', 'iter', 'next', 'to_string',
          'fmt', 'eq', 'hash', 'cmp', 'as_str', 'is_empty', 'first', 'last', 'json', 'error', 'render', 'value'}
CALL = re.compile(r'(?<![\w.])(\w+)\s*(?:::<[^>]*>)?\(')

def statement(lines, i):
    """Line `i` through the end of its statement (a call's `?` may sit lines below)."""
    out = []
    for l in lines[i - 1:i + 20]:
        out.append(l)
        if l.split(' //')[0].rstrip().endswith((';', '{')):
            break
    return '\n'.join(out)

def is_tail(lines, i):
    """The expression starting on line `i` is its block's last (no `;`, then `}`)."""
    depth = 0
    for j in range(i - 1, min(i + 20, len(lines))):
        code = STR.sub('""', lines[j].split(' //')[0]).rstrip()
        depth += code.count('(') - code.count(')') + code.count('[') - code.count(']')
        if depth > 0:
            continue
        nxt = next((l.strip() for l in lines[j + 1:j + 4] if l.strip() and not l.strip().startswith('//')), '')
        if nxt.startswith(('.', '?')):
            continue
        return not code.endswith((';', '{', ',')) and nxt.startswith('}')
    return False

def scan(path, calls=None):
    """(line, fn, write line, fallback) for each flagged fallback in `path`.

    Writes through a transaction (`&mut tx`) arm the function only at its
    `.commit()`: a fallback before that drops the transaction, rolling the
    writes back.
    """
    out = []
    lines = path.read_text(errors='replace').splitlines()
    fn = None; indent = 0; depth = 0; armed = None; started = False; pending_tx = None
    armed_depth = 0; last_return = in_return = False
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
        called = [c for c in CALL.findall(code) if c != fn and calls and c in calls] if not m else []
        # `return f(..)` leaves: its writes arm no later line
        # and a call in a match arm (`=> f(..)`) arms only that arm
        # and a block's tail expression (`Some(f(..).await)` before `}`) leaves that block
        tail = is_tail(lines, i)
        arming = [c for c in called if not code.lstrip().startswith('return ') and '=>' not in code and not tail]
        if armed is None:
            if OK in line or OK in lines[i - 2] or IDEMPOTENT.search(line):
                pass  # a write the author marked safe to redo (idempotent)
            elif WRITE.search(line) or any(calls[c][0] for c in arming):
                if TX.search(line) or TX.search(lines[i] if i < len(lines) else ''):
                    pending_tx = pending_tx or i
                else:
                    armed, armed_depth = i, depth
            elif pending_tx and '.commit()' in code:
                armed, armed_depth = pending_tx, depth
        elif OK not in line and OK not in lines[i - 2]:
            # a match pattern (`Err(Fallback("x")) =>`) produces nothing
            for f in FALLBACK.findall(line.split('=>')[-1] if '=>' in code else line):
                if f not in AW:
                    out.append((i, fn, armed, f))
            # a callee's fallback mapped to AFTER_WRITE on its own line is answered
            for c in ([] if any(a in statement(lines, i) for a in AW) and not os.environ.get('WS_ALL') else called):
                if calls[c][1]:
                    out.append((i, fn, armed, f'{c}() may fall back'))
        depth += code.count('{') - code.count('}')
        # a block that wrote and then returned: its writes reach no later line
        if armed and last_return and code.lstrip().startswith('}') and depth < armed_depth:
            armed = None
        if code.strip():
            in_return = in_return or code.lstrip().startswith('return ')
            last_return = in_return and code.rstrip().endswith(';')
            if code.rstrip().endswith(';'):
                in_return = False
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
    paths = sorted(root.rglob('*.rs'))
    calls = None if '--direct' in sys.argv else summaries(paths)
    n = 0
    for p in paths:
        for i, fn, armed, f in scan(p, calls):
            n += 1
            print(f'{p}:{i}: {f} after write at line {armed} in fn {fn}')
    print(f'{n} fallback(s) after a write', file=sys.stderr)
    sys.exit(1 if n else 0)

main()
