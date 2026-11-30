# frozen_string_literal: true
require "json"
puts({
  brand_configs: BrandConfig.order(:md5).map { |b| b.attributes.except("created_at").merge("variables_yaml" => b.read_attribute_before_type_cast("variables")) },
  accounts: Account.order(:id).pluck(:brand_config_md5),
  progresses: Progress.order(:id).map { |p| p.attributes.slice("context_type", "workflow_state", "completion", "message").merge("tag" => p.tag.gsub(/\d{4,}/, "N")).merge("user" => p.user_id.present?, "job" => p.delayed_job_id.present?) },
  jobs: Delayed::Job.order(:id).map { |d| d.attributes.slice("priority", "max_attempts", "queue", "tag", "strand").merge("singleton" => d.singleton&.gsub(/\d{4,}/, "N")).merge("handler" => d.handler.gsub(/\d{4,}/, "N")) }
}.to_json)
