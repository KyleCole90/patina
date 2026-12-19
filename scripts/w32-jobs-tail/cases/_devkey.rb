require "/gate/case_helper"
# DeveloperKey#manage_external_tools_multi_shard: cases/devkey_fail.sql makes
# the per-shard enqueue fail; Rails' bare `rescue` raises RetriableError.
gate_case do
  key = DeveloperKey.create!(name: "w32 key", email: "key@example.com")
  args = { n_strand: ["developer_key_tool_management", "site_admin"], priority: Delayed::LOW_PRIORITY, max_attempts: 4 }
  # as manage_external_tools does: from inside the key, so the sender is the key
  key.instance_exec { delay(**args).manage_external_tools_multi_shard(args, :update_tools_on_active_shard!, nil, Time.now.to_i) }
end
