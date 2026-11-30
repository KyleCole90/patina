# frozen_string_literal: true
# cc_verify.rb RAILS_ID RUST_ID: compare the new courses' attachment associations.
ids = ARGV.map(&:to_i)
rows = ids.map do |id|
  AttachmentAssociation.where(context_type: "Course", context_id: id).order(:attachment_id)
                       .map { |a| [a.attachment_id, a.user_id, a.context_concern, a.root_account_id] }
end
puts "rails=#{rows[0].inspect}\nrust =#{rows[1].inspect}\n#{(rows[0] == rows[1]) ? "SAME" : "DIFF"}"
