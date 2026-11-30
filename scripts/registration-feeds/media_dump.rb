# frozen_string_literal: true
require "json"
VOL = %w[id user_id context_id root_account_id attachment_id folder_id parent_folder_id created_at updated_at uuid modified_at unlock_at].freeze
def row(r) = r.attributes.to_h { |k, v| [k, VOL.include?(k) ? (v.nil? ? nil : "X") : v] }
puts({ media: MediaObject.order(:id).map { |m| row(m) },
       atts: Attachment.order(:id).map { |a| row(a).merge("namespace" => a.namespace == "account_#{Account.default.id}") },
       folders: Folder.order(:id).map { |f| row(f) },
       jobs: Delayed::Job.where("tag NOT LIKE ?", "%page_view%").order(:id).map { |j| [j.tag, j.strand, j.singleton&.gsub(/\d+/, "N"), j.max_attempts, j.priority, j.run_at > Time.now + 1.minute] } }.to_json)
