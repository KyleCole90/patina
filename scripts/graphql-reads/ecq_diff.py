#!/usr/bin/env python3
"""Gate 1 for GetEducatorContentQuality. Args: rails_url rust_url setup.json doc.graphql"""
import json, sys
from gqldiff import run
rails, rust, setup, docf = sys.argv[1:5]
S = json.load(open(setup))
doc = open(docf).read()
cases = [("teacher", S["teacher_pid"], {}), ("student", S["student_pid"], {}),
         ("reformatted doc", S["teacher_pid"], {})]
bad = run(rails.rstrip("/"), rust.rstrip("/"), "GetEducatorContentQuality", doc, cases[:2])
sys.exit(1 if bad else 0)
