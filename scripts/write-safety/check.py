#!/usr/bin/env python3
"""Flag a `Fallback(...)` reachable after a write in the same function.

A Fallback proxies the request to Rails, which then redoes every write Rust
already made. After the first write a handler must answer itself; an error
there returns `Fallback::AFTER_WRITE`, which `proxy::forward_parts` turns
into a 500 instead of proxying.

Heuristic, per Rust fn (brace-tracked): the first line that writes (SQL
INSERT/UPDATE/DELETE, a job enqueue, or a call to a function that writes)
arms the function; any later line naming a `Fallback` is reported. A line
opts out with `// write-safety: <why>` (on it or just above it): on a
write, when Rails' rerun of it is a no-op (an idempotent lazy write); on a
fallback, when no write precedes it on any path. The same comment above a
fn covers every write in it and its callees. A comment line
`// write-safety-reset: <why>` starts a branch no earlier write reaches
(another match arm, say): the function is unarmed again. A fn with
`// write-safety-answered: <why>` above it is one whose every caller maps
its fallback to `AFTER_WRITE` (or is answered itself): nothing in it is
flagged, and a call that propagates its fallback instead is.

  check.py [root]        print each flag; exit 1 when anything is flagged

Calls are followed transitively through the web and db crates: a function
writes when a write in its body or in anything it calls (the db crate's SQL
included, whatever the helper is named) reaches a return other than
`return Err(..)`, and it may fall back when it returns a `Result` and its
body names a `Fallback` or a call it propagates (`?`, `return`, its tail)
may.
A call resolves by its qualifier (`page::render`, `CourseShell::load`,
`Self::load_with`, a `use .. as db` alias, a module or directory name),
else by a name defined once in the file or crate. A `// write-safety:`
annotation on a write or fallback line covers every caller.

  check.py --direct      the per-function check alone (no callees)

Limits: textual order stands in for control flow, and method calls
(`x.f()`) aren't followed.
"""
import os, re, sys, pathlib

SQL_WRITE = r'\bINSERT\s+INTO\b|\bDELETE\s+FROM\b|\bUPDATE\s+(public\.)?"?\w+"?(\s+\w+)?\s+SET\b|^\s*"?\s*UPDATE\s+public\.\w+\s*$'
WRITE = re.compile(
    SQL_WRITE +
    r'|canvas_jobs::\w+::(enqueue|progress_process_job|create)\b|\benqueue(_ruby)?\(', re.I)
# a call named like a write, when it names no fn the checker can read
NAMED_WRITE = re.compile(
    r'((?:\w+::)+)((?:insert|create|update|delete|destroy|save|upsert|touch|record|write|soft_delete|mark|set)_(?!\w*_env\()\w*)\(',
    re.I)
DB_WRITE = re.compile(SQL_WRITE, re.I)
STD = re.compile(r'^(std|tokio)::|\bfs::')
# Lazy writes Rails' rerun finds done and skips (`lti_context_id ||= ...`).
IDEMPOTENT = re.compile(r'::set_\w*lti_context_id\(|::set_lti_1_1_id\(')
FALLBACK = re.compile(r'Fallback\("[^"]*"\)|Fallback::\w+\b|\bFallback\((?!_\))[A-Za-z_][\w.]*\)|map_err\(Fallback\)')
FN = re.compile(r'^\s*(pub(\([^)]*\))?\s+)?(const\s+)?(async\s+)?(unsafe\s+)?fn\s+(\w+)')
IMPL = re.compile(r'^\s*impl\b(?:\s*<[^{]*?>)?\s+(?:[\w:<>, ]+\s+for\s+)?(?:[\w]+::)*(\w+)')
OK = 'write-safety:'
RESET = 'write-safety-reset:'
ANSWERED = 'write-safety-answered:'
AW = ('Fallback::AFTER_WRITE', 'Fallback::after_write', 'Fallback::TEMPLATE_ERROR', 'Fallback::template_error')

STR = re.compile(r'"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])\'')
TX = re.compile(r'&mut \*?\w*tx\b|\(tx\b|\btx\.')
LOCAL = re.compile(r'\blet\s+(?:mut\s+)?(\w+)\s*(?::[^=]*)?=|\|\s*(?:mut\s+)?(\w+)\s*(?::[^|,]*)?[|,]')
# a fn passed by name: `.map_err(grade_err)`
FN_REF = re.compile(r'\bmap_err\(((?:\w+::)*)(\w+)\)')
CALL = re.compile(r'(?<![\w.:])((?:\w+::)*)(\w+)\s*(?:::<[^>]*>)?\(')
# names a bare (unqualified) call never resolves to: std methods and ctors
COMMON = {'new', 'get', 'set', 'insert', 'remove', 'push', 'len', 'from', 'into', 'map', 'clone', 'default',
          'parse', 'find', 'contains', 'with', 'call', 'run', 'send', 'take', 'build', 'iter', 'next', 'to_string',
          'fmt', 'eq', 'hash', 'cmp', 'as_str', 'is_empty', 'first', 'last', 'json', 'error', 'render', 'value',
          'Ok', 'Err', 'Some', 'Fallback'}
CRATES = {'web': 'crate', 'db': 'canvas_db'}


def code_of(line):
    return STR.sub('""', line.split(' //')[0]) if not line.lstrip().startswith('//') else ''


class Fn:
    def __init__(self, name, path, crate, impl, body, lines):
        self.name, self.path, self.crate, self.impl, self.body, self.lines = name, path, crate, impl, body, lines
        self.writes = self.falls = False
        self.rows = None
        self.locals = None

    def idempotent(self):
        """`// write-safety: why` among the comments above the fn: every write in
        it is one Rails' rerun finds done (a lazy find-or-create)."""
        return self.marked(OK)

    def answered(self):
        """`// write-safety-answered: why` above the fn: its callers answer
        its fallback themselves (`AFTER_WRITE`)."""
        return self.marked(ANSWERED)

    def marked(self, mark):
        j = self.body[0][0] - 2
        while j >= 0 and self.lines[j].lstrip().startswith(('//', '#[')):
            if mark in self.lines[j]:
                return True
            j -= 1
        return False

    def ret(self):
        """The return type."""
        sig = []
        for _, line in self.body:
            sig.append(code_of(line))
            if '{' in sig[-1]:
                break
        ret = ' '.join(sig).split('->', 1)
        return ret[1].split('{')[0] if len(ret) == 2 else ''

    def returns_result(self):
        """Only a fn returning a `Result` (or a `Fallback` itself, a converter
        like `grade_err`) hands a `Fallback` to its caller."""
        return re.search(r'\bResult\b|\bOutcome\b', self.ret()) is not None or self.ret().strip() == 'Fallback'

    def hands_fallback_to(self, caller):
        """A `GradeError::Fallback` has no `From` into `Fallback`: a web caller
        converts it on a line of its own, which is checked there."""
        return self.falls and not (caller.crate == 'web' and self.crate == 'db' and 'GradeError' in self.ret())

    def __repr__(self):
        return f'{self.path.name}:{self.name}'


def functions(path, lines=None):
    """[(fn name, impl type, [(line no, line)])] for each fn body in `path`."""
    out = []
    lines = lines or path.read_text(errors='replace').splitlines()
    fn = None; indent = 0; depth = 0; started = False; body = []
    impl = None; impl_indent = -1
    for i, line in enumerate(lines, 1):
        code = code_of(line)
        ind = len(line) - len(line.lstrip())
        if fn is None and line.strip():
            if ind <= impl_indent and not line.lstrip().startswith(('}', '//')) or (ind == 0 and line.startswith('}')):
                impl, impl_indent = None, -1
            im = IMPL.match(code)
            if im:
                impl, impl_indent = im.group(1), ind
        m = FN.match(line)
        if m and (fn is None or ind <= indent):
            if fn is not None and started:
                out.append((fn, impl, body))
            fn, indent, depth, started, body = m.group(6), ind, 0, False, []
        if fn is None:
            continue
        body.append((i, line))
        depth += code.count('{') - code.count('}')
        if '{' in code:
            started = True
        if started and depth <= 0:
            out.append((fn, impl if ind > impl_indent >= 0 else None, body)); fn = None
        elif not started and code.rstrip().endswith(';'):
            fn = None  # a declaration without a body
    return out


def aliases(text):
    """`use a::b::c as d` and `use a::b::{self as d}` -> {d: c}."""
    out = {}
    for u in re.findall(r'\buse\s+[^;]*;', text, re.S):
        for orig, new in re.findall(r'(\w+)\s+as\s+(\w+)', u):
            if orig == 'self':
                m = re.search(r'(\w+)::\{[^}]*\bself\s+as\s+' + new + r'\b', u)
                orig = m.group(1) if m else orig
            out[new] = orig
    return out


class Crate:
    """Every fn in the web and db crates, and how a call names one."""

    def __init__(self, roots):
        self.fns = []; self.by_key = {}; self.files = {}
        for crate, root in roots:
            for p in sorted(root.rglob('*.rs')):
                text = p.read_text(errors='replace'); lines = text.splitlines()
                rel = p.relative_to(root).with_suffix('').parts
                mods = [m for m in rel if m not in ('mod', 'lib')]
                self.files[p] = (crate, lines, aliases(text), {})
                for name, impl, body in functions(p, lines):
                    f = Fn(name, p, crate, impl, body, lines)
                    self.fns.append(f)
                    self.files[p][3].setdefault(name, []).append(f)
                    keys = {(None, name)} | {(m, name) for m in mods} | {(CRATES[crate], name)}
                    if impl:
                        keys.add((impl, name))
                    for k in keys:
                        self.by_key.setdefault(k, []).append(f)

    def resolve(self, caller, prefix, name):
        """The fn a call `prefix name(` in `caller` names, or None."""
        crate, _, alias, local = self.files[caller.path]
        quals = [q for q in prefix.split('::') if q]
        qual = quals[-1] if quals else None
        if qual == 'Self':
            qual = caller.impl
        if qual in ('crate', 'super', 'self'):
            qual = None
        qual = alias.get(qual, qual)
        if qual is None:
            if name in COMMON:
                return None
            if len(local.get(name, [])) == 1:
                return local[name][0]
            hits = [f for f in self.by_key.get((None, name), []) if f.crate == crate]
            return hits[0] if len(hits) == 1 else None
        hits = self.by_key.get((qual, name), [])
        if len(hits) > 1 and quals[:1] == ['canvas_db'] or crate == 'db':
            hits = [f for f in hits if f.crate == 'db'] if quals[:1] == ['canvas_db'] else hits
        return hits[0] if len(hits) == 1 else None

    def line_writes(self, f, line):
        return line_writes(f, line, self)

    def calls(self, f, i, code):
        """[(callee, prefix)] on line `i` of `f` that resolve."""
        if f.locals is None:
            # `let merge = |..|` and closure params: a bare call names them
            f.locals = {n for _, l in f.body for t in LOCAL.findall(code_of(l)) for n in t if n}
        out = []
        for prefix, name in CALL.findall(code) + FN_REF.findall(code):
            if not prefix and (name == f.name or name in f.locals):
                continue
            g = self.resolve(f, prefix, name)
            if g is not None and g is not f:
                out.append(g)
        return out

    def rows(self, f):
        """Per body line: (i, line, code, ok, calls, tail, writes itself). Cached."""
        if f.rows is None:
            f.rows = []
            for n, (i, line) in enumerate(f.body):
                comment = line.lstrip().startswith('//')
                code = '' if comment else code_of(line)
                ok = OK in line or OK in f.lines[i - 2]
                calls = self.calls(f, i, code) if n and not comment else []
                tail = bool(code.strip()) and is_tail(f.lines, i)
                lw = not comment and line_writes(f, line, self) and not IDEMPOTENT.search(line)
                f.rows.append((i, line, code, ok, calls, tail, lw))
        return f.rows

    def summarize(self):
        """Fixed point: a fn may fall back when its body or a callee it
        propagates does, and writes when a write (its own or a callee's)
        reaches one of its returns other than `return Err(..)`."""
        edges = {}
        for f in self.fns:
            direct_f = False; es = []
            for i, line, code, ok, calls, tail, _ in self.rows(f):
                if line.lstrip().startswith('//') or ok:
                    continue
                st = statement(f.lines, i)
                propagates = '?' in code_of(st) or code.lstrip().startswith('return ') or tail
                answered = any(a in st for a in AW)
                if not answered and any(x not in AW for x in FALLBACK.findall(line.split('=>')[-1] if '=>' in code else line)):
                    direct_f = True
                for g in calls:
                    es.append((g, propagates and not answered))
            f.can_fall = f.returns_result()
            f.falls = direct_f and f.can_fall
            f.writes = False
            edges[f] = es
        changed = True
        while changed:
            changed = False
            for f, es in edges.items():
                fl = f.falls or f.can_fall and any(g.hands_fallback_to(f) for g, p in es if p)
                if fl != f.falls:
                    f.falls, changed = fl, True
        callers = {}
        for f, es in edges.items():
            for g, _ in es:
                callers.setdefault(g, set()).add(f)
        todo = list(self.fns)
        while todo:
            f = todo.pop()
            if not f.writes and not f.idempotent() and scan(f, self, escapes=True):
                f.writes = True
                todo.extend(callers.get(f, ()))


IF_LET = re.compile(r'^\s*if let Some\((\w+)\) = ')


def answers(lines, i):
    """`if let Some(res) = f(..).await { return res; }`: what `f` wrote leaves
    with its answer (a `None` means it didn't take the request)."""
    m = IF_LET.match(code_of(lines[i - 1]))
    if not m:
        return False
    rest = code_of(lines[i - 1]).split('{', 1)[-1] + ' ' + (lines[i] if i < len(lines) else '')
    return re.match(r'\s*return ' + m.group(1) + r'\s*;', rest) is not None


def unanswered(f, crate):
    """Calls in `f` that hand an answered fn's fallback on unmapped."""
    if f.answered():
        return []
    out = []
    for i, line, code, ok, calls, tail, _ in crate.rows(f):
        if line.lstrip().startswith('//'):
            continue
        st = statement(f.lines, i)
        if any(a in st for a in AW):
            continue
        out.extend((i, g) for g in calls if g.answered())
    return out


def line_writes(f, line, crate):
    """The line writes itself: SQL, an enqueue, or a write-named call the
    checker can't follow (one it can is judged by its own summary)."""
    if f.crate == 'db':
        return DB_WRITE.search(line) is not None
    if WRITE.search(line):
        return True
    code = code_of(line)
    return any((crate is None or crate.resolve(f, prefix, name) is None) and not STD.search(prefix)
               for prefix, name in NAMED_WRITE.findall(code))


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


def scan(f, crate=None, escapes=False):
    """(line, write line, fallback) for each flagged fallback in `f`; with
    `escapes`, whether a write reaches a return other than `return Err(..)`.

    Writes through a transaction (`&mut tx`) arm the function only at its
    `.commit()`: a fallback before that drops the transaction, rolling the
    writes back.
    """
    out = []
    lines = f.lines
    depth = 0; armed = None; pending_tx = None
    armed_depth = 0; last_return = in_return = False; ret_err = False
    rows = crate.rows(f) if crate else [
        (i, l, code_of(l), OK in l or OK in lines[i - 2], [], is_tail(lines, i),
         line_writes(f, l, None) and not IDEMPOTENT.search(l))
        for i, l in f.body]
    for i, line, code, ok, called, tail, lw in rows:
        if line.lstrip().startswith('//'):
            if RESET in line:
                if escapes and armed:
                    return True
                armed, pending_tx = None, None
            continue
        # `return f(..)` leaves: its writes arm no later line
        # and a call in a match arm (`=> f(..)`) arms only that arm
        # and a block's tail expression (`Some(f(..).await)` before `}`) leaves that block
        leaving = code.lstrip().startswith('return ') or tail or answers(lines, i)
        arming = [g for g in called if not leaving and '=>' not in code]
        if escapes and not ok and not code.lstrip().startswith('return Err(') and any(g.writes for g in called if g not in arming):
            return True  # `return write(..)`, a tail call or a match arm that writes
        if armed is None:
            if ok or IDEMPOTENT.search(line):
                pass  # a write the author marked safe to redo (idempotent)
            elif lw or any(g.writes for g in arming):
                if TX.search(line) or TX.search(lines[i] if i < len(lines) else ''):
                    pending_tx = pending_tx or i
                else:
                    armed, armed_depth = i, depth
            elif pending_tx and '.commit()' in code:
                armed, armed_depth = pending_tx, depth
        elif not ok and not escapes:
            # a fallback its statement maps to AFTER_WRITE is answered
            st = statement(lines, i)
            if not any(a in st for a in AW) or os.environ.get('WS_ALL'):
                # a match pattern (`Err(Fallback("x")) =>`) produces nothing
                for x in FALLBACK.findall(line.split('=>')[-1] if '=>' in code else line):
                    if x not in AW:
                        out.append((i, armed, x))
                # a callee's fallback reaches the caller only through `?`, a return,
                # the tail or a `match` on it (`let _ =` and `if let Ok(..)` drop it)
                propagates = '?' in code_of(st) or code.lstrip().startswith('return ') or tail or re.search(r'\bmatch\b', code)
                for g in called if propagates else ():
                    if g.hands_fallback_to(f):
                        out.append((i, armed, f'{g.name}() may fall back'))
        depth += code.count('{') - code.count('}')
        # a block that wrote and then returned: its writes reach no later line
        if armed and last_return and code.lstrip().startswith('}') and depth < armed_depth:
            if escapes and not ret_err:
                return True
            armed = None
        if code.strip():
            if not in_return and code.lstrip().startswith('return '):
                ret_err = code.lstrip().startswith('return Err(')
            in_return = in_return or code.lstrip().startswith('return ')
            last_return = in_return and code.rstrip().endswith(';')
            if code.rstrip().endswith(';'):
                in_return = False
    if escapes:
        return armed is not None
    return out


def main():
    args = [a for a in sys.argv[1:] if not a.startswith('--')]
    crates = pathlib.Path(__file__).resolve().parents[2] / 'crates'
    web = pathlib.Path(args[0]) if args else crates / 'web' / 'src'
    crate = Crate([('web', web), ('db', crates / 'db' / 'src')])
    if '--direct' not in sys.argv:
        crate.summarize()
    else:
        crate = None if '--direct' in sys.argv else crate
    n = 0
    for f in (crate.fns if crate else Crate([('web', web)]).fns):
        if crate:
            for i, g in unanswered(f, crate):
                n += 1
                print(f'{f.path}:{i}: {g.name}() is answered by its callers, not this one, in fn {f.name}')
        if f.answered():
            continue
        for i, armed, x in scan(f, crate):
            n += 1
            print(f'{f.path}:{i}: {x} after write at line {armed} in fn {f.name}')
    print(f'{n} fallback(s) after a write', file=sys.stderr)
    sys.exit(1 if n else 0)


if __name__ == '__main__':
    main()
