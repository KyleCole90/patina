# Run with graphql/w22/probe.py after graphql/exec/setup.rb.
CASES = []
for label, query, variables in [
    ("roots", "{ __typename __schema { queryType { name } mutationType { name } subscriptionType { name } } }", {}),
    ("defaults", 'query Inspect($name: String = "Course") { t: __type(name: $name) { name kind fields { name type { kind name ofType { name } } } } }', {}),
    ("enum", 'query Inspect($name: String!, $all: Boolean!) { __type(name: $name) { enumValues(includeDeprecated: $all) { name isDeprecated } } }', {"name": "NodeType", "all": True}),
    ("missing", '{ __type(name: "Absent") { name } }', {}),
    ("inputs", '{ __type(name: "CreateDiscussionTopicInput") { inputFields { name defaultValue type { ...Ref } } } } fragment Ref on __Type { kind name ofType { kind name } }', {}),
    ("schema", '{ __schema { types { kind name fields(includeDeprecated: true) { name args { name } } inputFields { name } possibleTypes { name } interfaces { name } enumValues { name } } } }', {}),
    ("directives", '{ __schema { directives { name locations args { name defaultValue } } } }', {}),
    ("deep", '{ __type(name: "Query") { fields { name type { name ofType { name kind } } } } }', {}),
    ("mutation-name", "mutation { __typename }", {}),
]:
    for user in ["teacher_pid", "outsider_pid", "logged_out"]:
        CASES.append((label + "-" + user, None, query, variables, S.get(user), "w"))
