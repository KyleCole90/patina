"""First entry on a discussion with an originality tool configured."""
topic = S["g2"]
assignment = f"(SELECT assignment_id FROM discussion_topics WHERE id={topic})"
turnitin = f"UPDATE assignments SET turnitin_enabled=true WHERE id={assignment};"
lookup = f"""
INSERT INTO assignment_configuration_tool_lookups
  (assignment_id, context_type, tool_type, tool_vendor_code, tool_product_code, tool_resource_type_code)
VALUES ({assignment}, 'Account', 'Lti::MessageHandler', 'w26', 'originality', 'paper');
"""
binding = f"""
WITH family AS (
  INSERT INTO lti_product_families
    (vendor_code, product_code, vendor_name, root_account_id, created_at, updated_at)
  SELECT 'w26', 'originality', 'W26', root_account_id, '2026-01-01', '2026-01-01'
  FROM courses WHERE id={S['course']} RETURNING id, root_account_id
), proxy AS (
  INSERT INTO lti_tool_proxies
    (name, guid, shared_secret, product_family_id, product_version, workflow_state,
     context_type, context_id, raw_data, lti_version, created_at, updated_at)
  SELECT 'W26', 'w26-originality', 'test', id, '1', 'active', 'Account', root_account_id,
         '{{}}', '1', '2026-01-01', '2026-01-01' FROM family RETURNING id, context_id
), binding AS (
  INSERT INTO lti_tool_proxy_bindings
    (context_type, context_id, tool_proxy_id, enabled, created_at, updated_at)
  SELECT 'Account', context_id, id, true, '2026-01-01', '2026-01-01' FROM proxy
)
INSERT INTO lti_resource_handlers (resource_type_code, name, tool_proxy_id, created_at, updated_at)
SELECT 'paper', 'W26', id, '2026-01-01', '2026-01-01' FROM proxy;
"""
CASES = []
for label, sql, pid in (
    ("turnitin", turnitin, S["student_pid"]),
    ("missing-tool", lookup, S["student_pid"]),
    ("webhook", lookup + binding, S["student_pid"]),
    ("outsider", turnitin, S["outsider_pid"]),
    ("logged-out", turnitin, None),
):
    CASES.append((label, "ops_wave7.rs", "DOC_CREATE_ENTRY_PLAIN",
                  dict(discussionTopicId=str(topic), message="<p>First reply</p>"),
                  pid, "w", sql, "CreateDiscussionEntry"))
