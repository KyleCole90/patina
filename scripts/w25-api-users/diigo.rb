PluginSetting.create!(name: "diigo", settings: { "api_key" => "synthetic-key" })
UserService.register_from_params(user, service: "diigo", user_name: "a+b@example.test", password: "synthetic")
