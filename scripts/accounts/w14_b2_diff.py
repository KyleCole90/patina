#!/usr/bin/env python3
import os, sys; sys.path.insert(0, os.path.dirname(__file__))
from w14_lib import S, run
a = S["account_id"]
run([
    ("settings page 1", "admin", f"/accounts/{a}/settings"),
    ("settings page=1", "admin", f"/accounts/{a}/settings?page=1"),
    ("settings page 2", "admin", f"/accounts/{a}/settings?page=2"),
    ("settings followed link", "admin", f"/accounts/{a}/settings?context_id={a}&context_type=Account&page=2"),
    ("settings other query", "admin", f"/accounts/{a}/settings?foo=1&page=2"),
    ("settings page 3", "admin", f"/accounts/{a}/settings?page=3"),
    ("settings page abc", "admin", f"/accounts/{a}/settings?page=abc"),
    ("settings page 2 student", "stu", f"/accounts/{a}/settings?page=2"),
    ("sub settings page 2", "admin", f"/accounts/{S['sub']}/settings?page=2"),
    ("slack blank", "admin", f"/accounts/{a}", "POST", "_method=put&account%5Bslack%5D%5Bslack_api_key%5D=+"),
    ("settings after blank", "admin", f"/accounts/{a}/settings"),
    ("slack update", "admin", f"/accounts/{a}", "POST", "_method=put&account%5Bslack%5D%5Bslack_api_key%5D=WHATEVER+PEOPLE"),
    ("settings after slack", "admin", f"/accounts/{a}/settings?page=2"),
    ("slack short", "admin", f"/accounts/{a}", "POST", "_method=put&account%5Bslack%5D%5Bslack_api_key%5D=abc"),
    ("settings after short", "admin", f"/accounts/{a}/settings"),
    ("slack student", "stu", f"/accounts/{a}", "POST", "_method=put&account%5Bslack%5D%5Bslack_api_key%5D=hack"),
])
