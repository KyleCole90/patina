//! Frontend translation bundles (I18nTasks::GenerateJs).
use crate::Result;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};
use yaml_rust2::{Yaml, YamlLoader};

const CORE: [&str; 5] = ["date", "time", "number", "datetime", "support"];

fn convert(yaml: &Yaml) -> Result<Value> {
    Ok(match yaml {
        Yaml::Hash(map) => Value::Object(
            map.iter()
                .map(|(key, v)| {
                    Ok((
                        key.as_str().ok_or("non-string translation key")?.to_owned(),
                        convert(v)?,
                    ))
                })
                .collect::<Result<_>>()?,
        ),
        Yaml::Array(values) => Value::Array(values.iter().map(convert).collect::<Result<_>>()?),
        Yaml::String(s) => Value::String(s.clone()),
        Yaml::Integer(i) => (*i).into(),
        Yaml::Boolean(b) => (*b).into(),
        Yaml::Real(n) => n.parse::<f64>()?.into(),
        Yaml::Null => Value::Null,
        _ => return Err("invalid translation".into()),
    })
}

fn merge(dest: &mut Value, src: Value) {
    if let Value::Object(map) = src {
        if !dest.is_object() {
            *dest = json!({});
        }
        for (key, v) in map {
            merge(&mut dest[key], v);
        }
    } else {
        *dest = src;
    }
}

fn load_dir(dir: &Path, data: &mut Value) -> Result<()> {
    let mut files = fs::read_dir(dir)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    files.sort();
    for path in files {
        if path.ends_with("locales.yml") {
            continue;
        }
        match path.extension().and_then(|s| s.to_str()) {
            Some("yml") => {
                // These generated maps have tens of thousands of keys. Use
                // indexed maps to avoid quadratic duplicate-key checks.
                let text = fs::read_to_string(&path)?;
                let docs = YamlLoader::load_from_str(&text)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                if let Some(doc) = docs.first() {
                    merge(
                        data,
                        convert(doc).map_err(|e| format!("{}: {e}", path.display()))?,
                    );
                }
            }
            Some("rb") => {
                // The ordinal lambdas serialize as empty objects in Rails.
                if fs::read_to_string(&path)?.contains("ordinalized:") {
                    let locale = path.file_stem().unwrap().to_str().ok_or("invalid locale")?;
                    data[locale]["number"]["nth"] = json!({"ordinals":{}, "ordinalized":{}});
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn catalogue() -> Result<Value> {
    // ActiveSupport defaults absent from Canvas's English overrides.
    let mut data = json!({"en":{
        "time":{"am":"am","pm":"pm"},
        "number":{"nth":{"ordinals":{},"ordinalized":{}},
            "format":{"round_mode":"default"},
            "currency":{"format":{"negative_format":"-%u%n"}},
            "human":{"storage_units":{"units":{"zb":"ZB"}}}}
    }});
    load_dir(
        Path::new("gems/canvas_text_helper/config/locales"),
        &mut data,
    )?;
    for plugin in fs::read_dir("gems/plugins")? {
        let dir = plugin?.path().join("config/locales");
        if dir.is_dir() {
            load_dir(&dir, &mut data)?;
        }
    }
    load_dir(Path::new("config/locales"), &mut data)?;
    // The metadata file repeats keys. Psych retains the last value.
    merge(
        &mut data,
        canvas_core::yaml::decode(&fs::read_to_string("config/locales/locales.yml")?)?.as_json()?,
    );
    let csv = fs::read_to_string("config/locales/community.csv")?;
    let mut rows = csv.lines();
    let header = rows.next().ok_or("missing community header")?;
    for row in rows {
        let mut cells = row.split(',');
        let key = cells.next().unwrap();
        for (lang, url) in header.split(',').skip(1).zip(cells) {
            if !url.is_empty() {
                data[lang]["community"][key] = url.into();
            }
        }
    }
    Ok(data)
}

fn flatten(pool: &mut serde_json::Map<String, Value>, key: &str, value: &Value) {
    if let Value::Object(map) = value
        && !map.is_empty()
    {
        for (k, v) in map {
            flatten(pool, &format!("{key}.{k}"), v);
        }
    } else {
        pool.insert(key.to_string(), value.clone());
    }
}

fn bundle(data: &Value, locale: &str, keys: &[&str]) -> Result<String> {
    let mut langs = vec![locale];
    while let Some((parent, _)) = langs.last().unwrap().rsplit_once('-') {
        langs.push(parent);
    }

    let lookup = |key: &str| {
        langs.iter().find_map(|lang| {
            key.split('.')
                .try_fold(&data[*lang], |v, k| v.get(k))
                .filter(|v| !v.is_null())
        })
    };
    let mut pool = serde_json::Map::new();
    for key in CORE {
        if let Some(v) = lookup(key) {
            flatten(&mut pool, key, v);
        }
    }
    for &key in keys {
        if let Some(v) = lookup(key) {
            // I18n unescapes Markdown when resolving individual strings.
            let value = match v {
                Value::String(s) => Value::String(s.replace("\\*", "*")),
                _ => v.clone(),
            };
            pool.insert(key.to_owned(), value);
        }
    }
    let mut sorted = BTreeMap::<String, Value>::new();
    for (key, v) in pool {
        if let Some((base, form @ ("zero" | "one" | "two" | "few" | "many" | "other"))) =
            key.rsplit_once('.')
        {
            sorted.entry(base.to_owned()).or_default()[form] = v;
        } else {
            sorted.insert(key, v);
        }
    }
    Ok(serde_json::to_string(&sorted)?
        .replace('&', "\\u0026")
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029"))
}

pub fn generate() -> Result<()> {
    let index: Vec<Value> =
        serde_json::from_reader(fs::File::open("config/locales/generated/en-js-index.json")?)?;
    let keys = index
        .iter()
        .map(|v| v["key"].as_str().ok_or("missing translation key"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let out = Path::new("public/javascripts/translations");
    fs::create_dir_all(out)?;
    let data = catalogue()?;
    let mut locales = data.as_object().unwrap().keys().collect::<Vec<_>>();
    locales.sort();
    for locale in locales {
        if !locale
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err(format!("invalid locale {locale}").into());
        }
        println!("Generating JS for {locale}");
        fs::write(
            out.join(format!("{locale}.json")),
            bundle(&data, locale, &keys)?,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_uses_parent_language_without_filling_missing_english_phrases() {
        let data = json!({
            "en": {"missing":"only in English"},
            "fr": {"date":{"order":["day","month","year"]}, "count":{"one":"une", "other":"plusieurs"}},
            "fr-CA": {"count":{"one":"un"}, "label":"<a>&\\*"}
        });
        let actual = bundle(
            &data,
            "fr-CA",
            &["missing", "label", "count.other", "count.one"],
        )
        .unwrap();
        assert_eq!(
            actual,
            r#"{"count":{"other":"plusieurs","one":"un"},"date.order":["day","month","year"],"label":"\u003ca\u003e\u0026*"}"#
        );
    }
}
