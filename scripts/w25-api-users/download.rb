PluginSetting.where(name: "kaltura").delete_all
PluginSetting.create!("name" => "kaltura", settings: {
                        "partner_id" => "1234", "subpartner_id" => "123400", "domain" => "fake-kaltura-12:8080",
                        "resource_domain" => "kaltura.example.com", "rtmp_domain" => "rtmp.example.com", "protocol" => "http",
                        "secret_key" => "sek", "user_secret_key" => "usk", "player_ui_conf" => "11", "kcw_ui_conf" => "12",
                        "upload_ui_conf" => "13", "js_uploader" => "yes"
                      })
