"""Subsets of the registered module query, with aliases and anonymous access."""
CASES = []
query = """query GetModuleItemsQuery($moduleId: ID!, $cursor: String, $first: Int) {
  module: legacyNode(_id: $moduleId, type: Module) {
    ... on Module {
      moduleItemsConnection(first: $first, after: $cursor) {
        edges { node { title _id } }
      }
    }
  }
}"""
flag = """INSERT INTO feature_flags(context_type,context_id,feature,state,created_at,updated_at)
SELECT 'Account',root_account_id,'graphql_persisted_queries','on',now(),now() FROM courses WHERE id=%s
ON CONFLICT (context_type,context_id,feature) DO UPDATE SET state='on'""" % S["modules_course"]
for role in ("teacher", "student", "outsider", "logged-out"):
    for label, variables in (("valid", {"moduleId": str(S["visible_module"])}), ("invalid", {})):
        CASES.append((role + "-" + label, None, query, variables, S.get(role + "_pid"), "w", flag, "GetModuleItemsQuery"))
CASES.append(("no-flag", None, query, {}, None, "w", "", "GetModuleItemsQuery"))
