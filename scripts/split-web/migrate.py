#!/usr/bin/env python3
"""Move a worktree's uncommitted canvas-web work across the crate split.

  python3 rust/scripts/split-web/migrate.py [--dry-run] <worktree> [<post-split commit>]

<worktree> sits on a commit from before the split (canvas-web still one crate)
with uncommitted changes, tracked or new. <post-split commit> defaults to
rust-port. The tool:

  1. saves the work: `git diff --binary` and a tar of the new files, under
     /scratch/split-web-migrate/<worktree name>.<time>/;
  2. runs the split (this commit's split.py) on the worktree's base commit
     and on the worktree as edited, so every edit lands where the split puts
     the edited item: a shared module's core half or its area half, a new
     file in the crate its module now lives in;
  3. checks the worktree out at <post-split commit> (detached) and 3-way merges
     each changed file onto it (base: the split base, theirs: the split edit).
     A file that doesn't merge cleanly gets its hunks applied one by one with
     `patch`; hunks that don't apply go to <file>.rej.

It prints every file it could not merge cleanly. Nothing is lost: the saved
diff and tar hold the original work. --dry-run does steps 1-2 and reports what
step 3 would do without touching the worktree.
"""

import difflib
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
SPLIT_PATHS = ("rust/crates/", "rust/Cargo.toml", "rust/scripts/")


def git(wt, *args, binary=False, check=True):
    r = subprocess.run(["git", "-C", wt, *args], capture_output=True, check=False)
    if check and r.returncode:
        sys.exit(f"migrate: git {' '.join(args)}: {r.stderr.decode().strip()}")
    return r.stdout if binary else r.stdout.decode()


def blob(wt, rev, path):
    r = subprocess.run(["git", "-C", wt, "show", f"{rev}:{path}"], capture_output=True)
    return r.stdout if r.returncode == 0 else None


def is_split_path(p):
    return p == "rust/Cargo.toml" or p.startswith(SPLIT_PATHS)


def read(p):
    if not os.path.isfile(p):
        return None
    with open(p, "rb") as f:
        return f.read()


def write(p, data):
    os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, "wb") as f:
        f.write(data)


def tree_files(root):
    out = {}
    for dp, dirs, fs in os.walk(root):
        dirs[:] = [d for d in dirs if d not in ("target", "__pycache__")]
        for f in fs:
            full = os.path.join(dp, f)
            out[os.path.relpath(full, root)] = full
    return out


def run_split(root, split_dir):
    r = subprocess.run([sys.executable, os.path.join(split_dir, "split.py"), root], capture_output=True, text=True)
    if r.returncode:
        sys.exit(f"migrate: split failed on {root}:\n{r.stdout}{r.stderr}")


def merge(ours, base, theirs, path, rej):
    """(merged bytes or None to delete, problem or None)."""
    if ours == base:
        return theirs, None
    if ours == theirs:
        return ours, None
    if base is None or theirs is None or ours is None:
        what = "added" if base is None else "deleted" if theirs is None else "edited"
        if ours is None:
            return None, f"{what} here, but gone on the target commit (kept in the saved diff)"
        if theirs is None:
            return ours, "deleted here, but changed on the target commit; left as is"
        return ours, f"added here and on the target commit; your version is in {os.path.basename(rej)}"
    with tempfile.TemporaryDirectory() as d:
        o, b, t = (os.path.join(d, n) for n in ("ours", "base", "theirs"))
        for p, data in ((o, ours), (b, base), (t, theirs)):
            write(p, data)
        if subprocess.run(["git", "merge-file", "-q", o, b, t]).returncode == 0:
            return read(o), None
        # conflict: apply the hunks one at a time, rejects to <path>.rej
        write(o, ours)
        diff = "".join(difflib.unified_diff(
            base.decode(errors="surrogateescape").splitlines(True),
            theirs.decode(errors="surrogateescape").splitlines(True), "a/" + path, "b/" + path))
        r = subprocess.run(["patch", "--forward", "--fuzz=3", "--no-backup-if-mismatch", "-s", "-r", rej, o],
                           input=diff.encode(errors="surrogateescape"), capture_output=True)
        problem = None if r.returncode == 0 else f"some hunks did not apply: {os.path.basename(rej)}"
        return read(o), problem


def main():
    args = [a for a in sys.argv[1:] if a != "--dry-run"]
    dry = "--dry-run" in sys.argv
    if not args:
        sys.exit(__doc__)
    wt = os.path.abspath(args[0])
    target = git(wt, "rev-parse", "--verify", (args[1] if len(args) > 1 else "rust-port") + "^{commit}").strip()
    base = git(wt, "rev-parse", "HEAD").strip()
    if blob(wt, base, "rust/crates/web-core/Cargo.toml") is not None:
        sys.exit("migrate: the worktree is already past the split")
    if blob(wt, target, "rust/crates/web-core/Cargo.toml") is None:
        sys.exit(f"migrate: {target[:11]} is not a post-split commit")
    if git(wt, "symbolic-ref", "-q", "HEAD", check=False).strip():
        sys.exit("migrate: the worktree has a branch checked out; detach it first")

    name = os.path.basename(wt.rstrip("/"))
    save = os.path.join("/scratch/split-web-migrate", f"{name}.{time.strftime('%Y%m%dT%H%M%S')}")
    os.makedirs(save)
    # 1. save the work
    write(os.path.join(save, "full.diff"), git(wt, "diff", "--binary", "HEAD", binary=True))
    untracked = [p for p in git(wt, "ls-files", "-o", "--exclude-standard", "-z").split("\0") if p]
    with tarfile.open(os.path.join(save, "untracked.tar"), "w") as tf:
        for p in untracked:
            tf.add(os.path.join(wt, p), p)
    changed = {p for p in git(wt, "diff", "--name-only", "-z", "HEAD").split("\0") if p} | set(untracked)
    print(f"migrate: saved {len(changed)} changed files to {save}")

    # 2. split the base and the edited tree with the target commit's split.py
    split_dir = os.path.join(save, "split-web")
    os.makedirs(split_dir)
    for f in ("split.py", "modgraph.py", "groups.txt", "core.txt"):
        data = blob(wt, target, "rust/scripts/split-web/" + f)
        if data is not None:
            write(os.path.join(split_dir, f), data)
    base_root, edit_root = os.path.join(save, "base"), os.path.join(save, "edit")
    archive = git(wt, "archive", base, "rust/crates", "rust/Cargo.toml", "rust/scripts", binary=True)
    for root in (base_root, edit_root):
        os.makedirs(root)
        subprocess.run(["tar", "-x", "-C", root], input=archive, check=True)
    for p in changed:
        if is_split_path(p):
            src, dst = os.path.join(wt, p), os.path.join(edit_root, p)
            if os.path.isfile(src):
                write(dst, read(src))
            elif os.path.exists(dst):
                os.remove(dst)
    run_split(base_root, split_dir)
    run_split(edit_root, split_dir)

    # what changed, in the split layout; other paths are unchanged by the split
    bf, ef = tree_files(base_root), tree_files(edit_root)
    plan = {}  # path -> (base bytes, edited bytes)
    for p in set(bf) | set(ef):
        b, e = read(bf.get(p, "")), read(ef.get(p, ""))
        if b != e:
            plan[p] = (b, e)
    for p in changed:
        if not is_split_path(p):
            plan[p] = (blob(wt, base, p), read(os.path.join(wt, p)))

    # 3. move the worktree and merge
    problems = []
    results = {}
    for p, (b, e) in sorted(plan.items()):
        ours = blob(wt, target, p)
        merged, problem = merge(ours, b, e, p, os.path.join(wt, p) + ".rej")
        results[p] = merged
        if problem:
            problems.append((p, problem))
            if e is not None and (ours is None or problem.startswith("added here and")):
                write(os.path.join(wt, p) + ".rej" if not dry else os.path.join(save, "rej", p), e)
    if dry:
        print(f"migrate: --dry-run: {len(plan)} files would change on {target[:11]}")
    else:
        stale = os.path.join(save, "stale-untracked")
        for p in untracked:  # carried by the merge; the checkout would leave them behind
            src = os.path.join(wt, p)
            if os.path.exists(src) and not p.endswith(".rej"):
                os.makedirs(os.path.dirname(os.path.join(stale, p)), exist_ok=True)
                shutil.move(src, os.path.join(stale, p))
        git(wt, "checkout", "-q", "-f", "--detach", target)
        for p, data in results.items():
            dst = os.path.join(wt, p)
            if data is None:
                if os.path.exists(dst):
                    os.remove(dst)
            else:
                write(dst, data)
        print(f"migrate: {name} is at {target[:11]} with {len(plan)} files changed")
    shutil.rmtree(base_root)
    shutil.rmtree(edit_root)
    for p, problem in problems:
        print(f"migrate: NOT CLEAN {p}: {problem}")
    if problems:
        print(f"migrate: the original work is in {save}/full.diff and untracked.tar")
        sys.exit(2)


if __name__ == "__main__":
    main()
