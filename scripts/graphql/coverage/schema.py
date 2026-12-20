"""Read the Rails introspection result from the replay server."""
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from w30 import probe


def introspect():
    ref = "kind name"
    for _ in range(7):
        ref = "kind name ofType { " + ref + " }"
    query = """{ __schema { queryType { name } mutationType { name }
      types { name kind interfaces { name } possibleTypes { name }
        enumValues { name }
        fields(includeDeprecated:true) { name type { REF }
          args { name defaultValue type { REF } } }
        inputFields { name defaultValue type { REF } }
      } } }""".replace("REF", ref)
    status, body, _ = probe.send(probe.ip(f"canvas-test-server-{probe.SLOT}"),
                                 probe.S["admin_pid"], query, {})
    if status != 200 or "errors" in json.loads(body):
        raise RuntimeError((status, body[:500]))
    return json.loads(body)["data"]["__schema"]


if __name__ == "__main__":
    json.dump(introspect(), sys.stdout)
