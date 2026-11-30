#!/usr/bin/env bash
# courses#users with a token and page=0, on each twin's server
fx=$1; rails=$2; rust=$3
for side in rails rust; do
  base=$([[ $side == rails ]] && echo "$rails" || echo "$rust")
  c=$(python3 -c "import json,sys;print(json.load(open('$fx'))['$side']['course'])")
  t=$(python3 -c "import json,sys;print(json.load(open('$fx'))['$side']['token'])")
  code=$(curl -s -o /dev/null -w '%{http_code}' -H "Host: www.example.com" -H "Authorization: Bearer $t" "$base/api/v1/courses/$c/users?page=0")
  echo "users page=0 $side $code"
done
