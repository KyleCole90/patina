//! Exact port of `I18nliner::Processors::FeatureFlagYamlProcessor` (`lib/tasks/i18nliner.rake`).
use super::TranslationHash;
use super::inflector::infer_key_from_str;
use crate::translations::yaml_ops::key_to_string;
use canvas_core::yaml::{self, Value};
use std::{fs, path::Path};

pub fn check_file(
    path: &Path,
    translations: &mut TranslationHash,
    translation_count: &mut usize,
) -> std::result::Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let doc = yaml::decode(&text).map_err(|e| e.to_string())?;
    let Some(entries) = doc.as_hash() else {
        return Ok(());
    };
    for (name_val, def_val) in entries {
        let name = key_to_string(name_val);
        for field in ["display_name", "description"] {
            *translation_count += 1;
            translations.set_line(name.clone());
            let Some(field_val) = def_val.get(field) else {
                continue;
            };
            match field_val {
                Value::Str(s) => {
                    let key = infer_key_from_str(s, false);
                    translations.insert(&key, Value::Str(s.clone()))?;
                }
                Value::Hash(pairs) | Value::HashWithIndifferentAccess(pairs) => {
                    if let Some((k, v)) = pairs.iter().find(|(k, _)| key_to_string(k) != "wrapper")
                    {
                        let key = key_to_string(k);
                        translations.insert(&key, v.clone())?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}
