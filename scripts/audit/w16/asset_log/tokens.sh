#!/usr/bin/env bash
# token API requests that log: courses#show, collaborations and conferences index
fx=$1; rails=$2; rust=$3
for side in rails rust; do
  base=$([[ $side == rails ]] && echo "$rails" || echo "$rust")
  c=$(python3 -c "import json;print(json.load(open('$fx'))['$side']['course'])")
  t=$(python3 -c "import json;print(json.load(open('$fx'))['$side']['token'])")
  for p in "courses/$c" "courses/$c/collaborations" "courses/$c/conferences" "courses/$c/all_quizzes"; do
    code=$(curl -s -o /dev/null -w '%{http_code}' -H "Host: www.example.com" -H "Authorization: Bearer $t" "$base/api/v1/$p")
    echo "token $p $side $code"
  done
done
