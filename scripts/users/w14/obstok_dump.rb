# frozen_string_literal: true
puts({ links: UserObservationLink.order(:id).map { |l| [l.student.name, l.observer.name, l.workflow_state, l.root_account_id == Account.default.id] },
       touched: User.order(:id).map { |u| [u.name, (u.updated_at - u.created_at) > 1.5] } }.to_json)
