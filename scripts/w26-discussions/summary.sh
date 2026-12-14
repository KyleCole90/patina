#!/usr/bin/env bash
# Exercise both Rails credential sources against the private Bedrock service.
set -euo pipefail
d=$(cd "$(dirname "$0")" && pwd)
cd "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/.."
dir=$(mktemp -d)
network=$(docker inspect -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}{{end}}' canvas-lms-postgres-1)
stop_servers() {
  docker rm -f canvas-test-server-10 canvas-rust-test-server-10 >/dev/null 2>&1 || true
}
cleanup() {
  stop_servers
  docker rm -f discussions-bedrock-10 >/dev/null 2>&1 || true
  rm -rf "$dir"
}
trap cleanup EXIT
docker run -d --rm --network "$network" --name discussions-bedrock-10 \
  -v "$PWD/rust/scripts/fakes/file_services.py:/service.py:ro" python:3-alpine python /service.py bedrock >/dev/null
printf 'test:\n  addr: file\n' >"$dir/vault.yml"
cat >"$dir/vault_contents.yml" <<'YAML'
test:
  aws/creds/summary:
    access_key: test-access
    secret_key: test-secret
    security_token: test-session
    ttl: 600
YAML
cat >"$dir/dynamic_settings.yml" <<'YAML'
test:
  private:
    canvas:
      bedrock.yml: |
        vault_credential_path: aws/creds/summary
        bedrock_region: us-west-2
YAML
base="-e AWS_ENDPOINT_URL_BEDROCK_RUNTIME=http://discussions-bedrock-10:8080 -e AWS_EC2_METADATA_DISABLED=true"
for file in vault.yml vault_contents.yml dynamic_settings.yml; do
  base+=" -v $dir/$file:/usr/src/app/config/$file:ro"
done
stop_servers
W26_MOUNTS="$base" "$d/run.sh" summary
# ActiveSupport::EncryptedFile uses the same serializer and cipher as credentials.
docker exec -i canvas-test-server-10 bundle exec ruby -ractive_support -ractive_support/encrypted_file -rpathname - <<'RUBY'
File.write("/tmp/test.key", ActiveSupport::EncryptedFile.generate_key)
file = ActiveSupport::EncryptedFile.new(content_path: Pathname("/tmp/test.yml.enc"), key_path: Pathname("/tmp/test.key"), env_key: "W26_TEST_KEY", raise_if_missing_key: true)
file.write("bedrock_creds:\n  aws_access_key_id: test-access\n  aws_secret_access_key: test-secret\n  aws_security_token: test-session\n")
RUBY
mkdir "$dir/credentials"
for file in test.key test.yml.enc; do
  docker cp "canvas-test-server-10:/tmp/$file" "$dir/credentials/$file"
  chmod 644 "$dir/credentials/$file"
done
base+=" -v $dir/credentials:/usr/src/app/config/credentials:ro"
stop_servers
printf 'test: {}\n' >"$dir/dynamic_settings.yml"
W26_MOUNTS="$base" "$d/run.sh" summary
docker logs discussions-bedrock-10
