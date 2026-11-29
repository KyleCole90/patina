# frozen_string_literal: true
puts({ names: User.order(:id).pluck(:name), ccs: CommunicationChannel.order(:id).pluck(:path, :workflow_state) }.to_json)
