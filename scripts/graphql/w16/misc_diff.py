#!/usr/bin/env python3
"""Wave 16 gate 1: comment bank count for another user, GetMentionableUsers.
Args: rails rust setup.json docs_dir"""
import json, os, sys
sys.path.insert(0, "rust/scripts/graphql-reads")
from gqldiff import run
rails, rust, setup, docs = sys.argv[1:5]
S = json.load(open(setup))
cb = open("rust/scripts/graphql-reads/comment_bank_count.graphql").read()
mu = open(os.path.join(docs, "get_mentionable_users.graphql")).read()
bad = run(rails.rstrip("/"), rust.rstrip("/"), "SpeedGraderLegacy_CommentBankItemsCount", cb, [
    ("teacher self", S["teacher_pid"], {"userId": str(S["teacher_id"])}),
    ("teacher -> student", S["teacher_pid"], {"userId": str(S["s1_id"])}),
    ("teacher -> missing user", S["teacher_pid"], {"userId": "999999999"}),
    ("student -> teacher", S["s1_pid"], {"userId": str(S["teacher_id"])}),
    ("outsider -> student", S["outsider_pid"], {"userId": str(S["s1_id"])}),
])
mv = lambda t: {"discussionTopicId": str(S[t]), "searchTerm": "", "after": None}
bad += run(rails.rstrip("/"), rust.rstrip("/"), "GetMentionableUsers", mu, [
    ("teacher plain", S["teacher_pid"], mv("topic")),
    ("student plain", S["s1_pid"], mv("topic")),
    ("teacher big #1", S["teacher_pid"], mv("big")),
    ("teacher big #2", S["teacher_pid"], mv("big")),
    ("teacher big #3", S["teacher_pid"], mv("big")),
    ("teacher anonymous", S["teacher_pid"], mv("anon")),
    ("teacher graded", S["teacher_pid"], mv("graded")),
    ("outsider plain", S["outsider_pid"], mv("topic")),
])
sys.exit(1 if bad else 0)
