use crate::util::{parameterize, underscore};
use crate::yard::YardClass;
use indexmap::IndexMap;
use std::fs;
use std::path::Path;

/// Mirrors `ApiScopeMappingWriter#generate_scope_mapper` -> writes `lib/api_scope_mapper.rb`.
pub fn generate_scope_mapper(
    repo_root: &Path,
    resources: &[(String, Vec<&YardClass>)],
) -> Result<(), String> {
    let mut mapping: IndexMap<String, IndexMap<String, String>> = IndexMap::new();
    let mut resource_lookup: IndexMap<String, String> = IndexMap::new();

    for (name, controllers) in resources {
        for controller in controllers {
            let scope_resource = underscore(&controller.name).replace("_controller", "");
            let mut children: IndexMap<String, String> = IndexMap::new();
            for child in &controller.methods {
                let is_api = child.tags.iter().any(|t| t.tag_name == "API")
                    && !child
                        .tags
                        .iter()
                        .any(|t| t.tag_name.eq_ignore_ascii_case("internal"));
                if !is_api {
                    continue;
                }
                let resource = underscore(&parameterize(name));
                children.insert(child.name.clone(), resource.clone());
                resource_lookup.insert(resource, name.clone());
            }
            if let Some(existing) = mapping.get_mut(&scope_resource) {
                for (k, v) in children {
                    existing.insert(k, v);
                }
            } else {
                mapping.insert(scope_resource, children);
            }
        }
    }

    let mut out = String::from(concat!(
        "# frozen_string_literal: true\n",
        "\n",
        "#\n",
        "# Copyright (C) 2018 - present Instructure, Inc.\n",
        "#\n",
        "# This file is part of Canvas.\n",
        "#\n",
        "# Canvas is free software: you can redistribute it and/or modify it under\n",
        "# the terms of the GNU Affero General Public License as published by the Free\n",
        "# Software Foundation, version 3 of the License.\n",
        "#\n",
        "# Canvas is distributed in the hope that it will be useful, but WITHOUT ANY\n",
        "# WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR\n",
        "# A PARTICULAR PURPOSE. See the GNU Affero General Public License for more\n",
        "# details.\n",
        "#\n",
        "# You should have received a copy of the GNU Affero General Public License along\n",
        "# with this program. If not, see <http://www.gnu.org/licenses/>.\n",
        "#\n",
        "\n",
        "###########################################################################################\n",
        "###         This file is auto generated, any changes made directly will be lost.        ###\n",
        "###              To regenerate this file run `bundle exec rake doc:api`                 ###\n",
        "###                                                                                     ###\n",
        "###                   The template for this file is located here:                       ###\n",
        "###                doc/api/fulldoc/html/api_scopes/scope_mapper_template.erb            ###\n",
        "###########################################################################################\n",
        "\n",
        "class ApiScopeMapper\n",
        "  SCOPE_MAP = {\n",
    ));

    let total = mapping.len();
    for (i, (controller, children)) in mapping.iter().enumerate() {
        let comma = if i + 1 < total { "," } else { "" };
        if children.is_empty() {
            out.push_str(&format!("    {controller}: {{}}.freeze{comma}\n"));
        } else {
            out.push_str(&format!("    {controller}: {{\n"));
            let clen = children.len();
            for (j, (action, resource)) in children.iter().enumerate() {
                let ccomma = if j + 1 < clen { "," } else { "" };
                out.push_str(&format!("      {action}: :{resource}{ccomma}\n"));
            }
            out.push_str(&format!("    }}.freeze{comma}\n"));
        }
    }

    out.push_str(concat!(
        "  }.freeze\n",
        "\n",
        "  RESOURCE_NAMES = {\n",
        "    oauth2: -> { I18n.t(\"OAuth 2\") },\n",
        "    peer_services: -> { I18n.t(\"Peer Services\") },\n",
        "    ",
    ));

    let rlines: Vec<String> = resource_lookup
        .iter()
        .map(|(k, v)| format!("{k}: -> {{ I18n.t({}) }}", ruby_inspect_str(v)))
        .collect();
    out.push_str(&rlines.join(",\n    "));

    out.push_str(concat!(
        "\n",
        "  }.freeze\n",
        "\n",
        "  def self.lookup_resource(controller, action)\n",
        "    controller_class = controller.to_s.split(\"/\").last.to_sym\n",
        "    SCOPE_MAP.dig(controller_class, action)\n",
        "  end\n",
        "\n",
        "  def self.name_for_resource(resource)\n",
        "    RESOURCE_NAMES[resource]&.call\n",
        "  end\n",
        "end\n",
    ));

    fs::write(repo_root.join("lib/api_scope_mapper.rb"), out).map_err(|e| e.to_string())?;
    Ok(())
}

fn ruby_inspect_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
