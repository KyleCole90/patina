# frozen_string_literal: true
puts EnrollmentTerm.order(:id).map { |t| t.attributes.except("id", "root_account_id", "created_at", "updated_at") }.push(EnrollmentDatesOverride.order(:id).map { |o| o.attributes.slice("enrollment_type", "start_at", "end_at", "stuck_sis_fields") }).to_json
