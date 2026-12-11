root.settings[:require_confirmed_email] = true
root.save!
teacher.communication_channels.email.update_all(workflow_state: "unconfirmed")
admin.communication_channels.email.update_all(workflow_state: "unconfirmed")
