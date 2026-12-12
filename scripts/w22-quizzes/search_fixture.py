"""Run the configured Smart Search cases on isolated slot containers."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from llm_fixture import Fixture


def ip(server):
    return subprocess.check_output(
        ["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", server],
        text=True,
    ).strip()


def main():
    d = Path(__file__).resolve().parent
    env = os.environ.copy()
    slot = env["SLOT"]
    rails = f"canvas-search-rails-{slot}"
    rust = f"canvas-search-rust-{slot}"
    service = Fixture(env["CANVAS_TEST_SERVER_NAME"])
    env.update(CANVAS_TEST_SERVER_NAME=rails, CANVAS_RUST_SERVER_NAME=rust,
               CANVAS_RUST_UPSTREAM=f"http://{rails}:3000", SEARCH_URL=service.url)
    with tempfile.TemporaryDirectory() as tmp:
        credentials = Path(tmp) / "credentials.test.yml"
        credentials.write_text("bedrock_creds:\n  aws_access_key_id: fixture\n  aws_secret_access_key: fixture-secret\n")
        for name in ("CANVAS_TEST_SERVER_ARGS", "CANVAS_RUST_SERVER_ARGS"):
            env[name] += (f" -v {credentials}:/usr/src/app/config/credentials.test.yml:ro"
                          f" -e AWS_ENDPOINT_URL_BEDROCK_RUNTIME={service.url} -e RAILS_ENV=test")
        try:
            subprocess.run(["rust/scripts/rails-test-server.sh"], env=env, check=True)
            if env.get("RAILS_ONLY") != "1":
                subprocess.run(["rust/scripts/rust-test-server.sh"], env=env, check=True)
            else:
                rust = rails
            seed = f"docker exec -i -e DISABLE_SPRING=1 {rails} bundle exec rails runner - < '{d}/search.rb'"
            subprocess.run([sys.executable, "-B", str(d / "diff.py"), "search", f"http://{ip(rails)}:3000",
                            f"http://{ip(rust)}:3000", seed, f"canvas_test_{slot}", rails], env=env, check=True)
        finally:
            for script in ("rails", "rust"):
                subprocess.run([f"rust/scripts/{script}-test-server.sh", "--stop"], env=env, check=False)


if __name__ == "__main__":
    main()
