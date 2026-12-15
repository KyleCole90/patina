root.update!(allowed_services: "+google_drive,+avatars")
PluginSetting.create!(name: "google_drive", settings: { client_id: "client", client_secret: "secret", redirect_uri: "https://www.example.com/oauth_success" })
