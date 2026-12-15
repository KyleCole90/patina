#!/usr/bin/env bash
# Regenerates the stored IntrospectionQuery answer from a running Rails test
# server, and the app/graphql inputs hash the lib test checks it against.
# Never hand-edit crates/web-graphql/src/routes/graphql/introspection/*.
# Usage: SLOT=n rust/scripts/graphql-introspection/regen.sh
set -euo pipefail
cd "$(dirname "$0")/../../.."
slot=${SLOT:?}
rc=canvas-test-server-$slot
out=rust/crates/web-graphql/src/routes/graphql/introspection
ip=$(docker inspect "$rc" -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}')
# any logged-in user gets the same answer; make one
pid=$(docker exec -e DISABLE_SPRING=1 "$rc" bin/rails runner '
u = User.create!(name: "introspection"); puts u.pseudonyms.create!(unique_id: "introspection#{SecureRandom.hex(6)}@example.com", account: Account.default).id' | tail -1)
python3 rust/scripts/graphql-introspection/fetch.py "http://$ip:3000" "$pid" > "$out/response.json.new"
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert "errors" not in d and d["data"]["__schema"]["types"], "bad answer"' "$out/response.json.new"
mv "$out/response.json.new" "$out/response.json"
python3 rust/scripts/graphql-introspection/inputs_hash.py > "$out/inputs.sha256"
echo "wrote $out/response.json ($(wc -c < "$out/response.json") bytes), inputs $(cat "$out/inputs.sha256")"
