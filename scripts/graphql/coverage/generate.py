"""Generate independent field selections from a Rails introspection response."""
import base64
import json
from collections import deque


def named(ref):
    while ref.get("ofType"):
        ref = ref["ofType"]
    return ref["name"]


def generate(schema, seed):
    types = {t["name"]: t for t in schema["types"] if not t["name"].startswith("__")}
    query = schema["queryType"]["name"]
    ids = {name: seed[key] for name, key in {
        "Account": "root", "User": "student_id", "Discussion": "topic",
        "DiscussionEntry": "entry1", "CommunicationChannel": "channel",
        "GroupSet": "group_category", "AssignmentGroup": "assignment_group",
        "LearningOutcome": "outcome", "LearningOutcomeGroup": "outcome_group",
        "StandardGradeStatus": "standard_status", "CustomGradeStatus": "custom_status",
        "CommentBankItem": "comment_bank_item", "AllocationRule": "allocation_rule",
    }.items()}
    ids["ModuleItem"] = seed["module_items"][0]

    def relay(name):
        key = ids.get(name, seed.get(name.lower(), 1))
        return base64.b64encode(f"{name}-{key}".encode()).decode()

    def selection(owner, field):
        name = field["name"]
        target = named(field["type"])
        course = seed["course"]
        values = dict(first=2, perPage=2, userId=str(seed["student_id"]),
                      courseIds=[str(course)], recipientIds=[str(seed["student_id"])],
                      courseId=str(course), accountId=str(seed["root"]),
                      assignmentId=str(seed["assignment"]), contextId=str(course),
                      targetContextId=str(course), contextCode=f"course_{course}",
                      assetString=f"course_{course}", ids=[str(course)])
        if owner == query:
            values["id"] = relay("Course") if name == "node" else str(ids.get(target, seed.get(name, 1)))
            values["_id"] = str(course)
        args = []
        for a in field["args"]:
            key = a["name"]
            required = a["type"]["kind"] == "NON_NULL" and a["defaultValue"] is None
            if not required and key != "first" and not (owner == query and key in ("id", "ids", "accountId")):
                continue
            kind = types[named(a["type"])]
            if kind["kind"] == "ENUM":
                options = [v["name"] for v in kind["enumValues"]]
                value = next((v for v in options if v.lower() == "course"), options[0])
            else:
                value = json.dumps(values.get(key, "Course"))
            args.append(f"{key}:{value}")
        return name + ("(" + ",".join(args) + ")" if args else "")

    # Prefer natural roots, then seeded Relay nodes, then shortest nested paths.
    paths = {query: ()}
    queue = deque([query])
    while queue:
        owner = queue.popleft()
        t = types[owner]
        links = [(named(f["type"]), selection(owner, f)) for f in t["fields"] or []]
        links += [(v["name"], "... on " + v["name"]) for v in t["possibleTypes"] or []]
        if owner == query:
            links += [(n, f'node(id:"{relay(n)}") {{ ... on {n}')
                      for n, obj in types.items() if obj["kind"] == "OBJECT"
                      and any(i["name"] == "Node" for i in obj["interfaces"] or [])]
        for target, link in links:
            if target not in paths and types[target]["kind"] in ("OBJECT", "INTERFACE", "UNION"):
                paths[target] = paths[owner] + tuple(link.split(" { "))
                queue.append(target)

    for name, obj in types.items():
        if obj["kind"] != "OBJECT":
            continue
        if name not in paths:
            # Mutation-only and orphan objects have no read path. Compare
            # declared payload fields without executing arbitrary writes.
            yield name, None, '{__type(name:"%s"){fields(includeDeprecated:true){name type{kind name ofType{kind name ofType{kind name ofType{kind name}}}}}}}' % name
            continue
        for f in obj["fields"]:
            target = types[named(f["type"])]
            doc = selection(name, f)
            if target["kind"] in ("OBJECT", "INTERFACE", "UNION"):
                has_id = any(x["name"] == "id" for x in target["fields"] or [])
                doc += " { __typename" + (" id" if has_id else "") + " }"
            for parent in reversed(paths[name]):
                doc = parent + " { " + doc + " }"
            yield name, f["name"], "{ " + doc + " }"


def argument_variants(schema, seed):
    """Course list probes with actual nodes, including an empty-result filter."""
    course = next(t for t in schema["types"] if t["name"] == "Course")
    user = json.dumps(str(seed["student_id"]))
    variants = {
        "usersConnection": {"userIds": f"[{user}]", "sort": "{field:name,direction:desc}",
                            "filter": "{enrollmentTypes:[StudentEnrollment],excludeTestStudents:true}"},
        "submissionsConnection": {"studentIds": f"[{user}]", "orderBy": "[{field:gradedAt,direction:descending}]",
                                  "filter": '{updatedSince:"2100-01-01T00:00:00Z"}'},
        "filesConnection": {"filter": '{searchTerm:"nonexistent"}'},
        "groupsConnection": {"includeNonCollaborative": "true"},
        "groupSetsConnection": {"includeNonCollaborative": "true"},
        "groupSets": {"includeNonCollaborative": "true"},
        "submissionStatistics": {"observedUserId": user},
    }
    variants["usersConnectionCount"] = variants["usersConnection"]
    for field in course["fields"]:
        name = field["name"]
        for arg in field["args"]:
            key = arg["name"]
            value = variants.get(name, {}).get(key)
            if value is None:
                continue
            selection = f"{name}({key}:{value})"
            if name.endswith("Connection"):
                selection += " { nodes { _id } pageInfo { hasNextPage } }"
            elif name == "groupSets":
                selection += " { _id }"
            elif name == "submissionStatistics":
                selection += " { submittedAndGradedCount submittedNotGradedCount }"
            yield "Course", name, '{ course(id:"%s") { %s } }' % (seed["course"], selection)
