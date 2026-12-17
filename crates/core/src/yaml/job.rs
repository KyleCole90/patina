//! Job payloads have additional Psych tags. Keep these inert and separate
//! from the allowlist used by serialized model attributes.
use super::{Error, Parser, RubyValue as R};
use libyaml_safer::EventData::{self, *};
use std::collections::HashMap;

pub fn decode_job(src: &str) -> Result<R, Error> {
    let mut parser = Parser::new(src);
    if !matches!(parser.event()?, StreamStart { .. }) || !matches!(parser.event()?, DocumentStart { .. }) {
        return Err(Error::InvalidScalar("empty job".into()));
    }
    let first = parser.event()?;
    let value = node(&mut parser, first, &mut HashMap::new(), 0)?;
    if !matches!(parser.event()?, DocumentEnd { .. }) || !matches!(parser.event()?, StreamEnd) {
        return Err(Error::InvalidScalar("expected one job".into()));
    }
    Ok(value)
}

fn node(parser: &mut Parser<'_>, event: EventData, anchors: &mut HashMap<String, R>, depth: usize) -> Result<R, Error> {
    if depth > 128 {
        return Err(Error::Unsupported("job nesting too deep".into()));
    }
    let (anchor, value) = match event {
        Alias { anchor } => return anchors.get(&anchor).cloned().ok_or(Error::InvalidScalar(anchor)),
        Scalar {
            anchor,
            tag,
            value,
            quoted_implicit,
            ..
        } => {
            let v = match tag.as_deref() {
                Some("!ruby/class") => R::Class(value),
                Some("!ruby/module") => R::Module(value),
                Some(t) if t.starts_with("!ruby/ActiveRecord:") => {
                    let class = t["!ruby/ActiveRecord:".len()..].to_owned();
                    match value.parse() {
                        Ok(id) => R::ActiveRecord { class, id },
                        Err(_) => R::ActiveRecordKey { class, key: value },
                    }
                }
                t => parser.apply_tag_scalar(t, &value, quoted_implicit)?.into(),
            };
            (anchor, v)
        }
        SequenceStart { anchor, .. } => {
            let mut items = vec![];
            loop {
                let event = parser.event()?;
                if matches!(event, SequenceEnd) {
                    break;
                }
                items.push(node(parser, event, anchors, depth + 1)?);
            }
            (anchor, R::Array(items))
        }
        MappingStart { anchor, tag, .. } => {
            let mut fields = vec![];
            loop {
                let key = parser.event()?;
                if matches!(key, MappingEnd) {
                    break;
                }
                let key = node(parser, key, anchors, depth + 1)?;
                let event = parser.event()?;
                fields.push((key, node(parser, event, anchors, depth + 1)?));
            }
            let v = match tag.as_deref() {
                None | Some("tag:yaml.org,2002:map" | "!ruby/hash:Hash") => R::Hash(fields),
                Some("!ruby/hash:ActiveSupport::HashWithIndifferentAccess") => R::HashWithIndifferentAccess(fields),
                Some("!ruby/struct") => R::Struct {
                    class: String::new(),
                    fields,
                },
                Some(t) if t.starts_with("!ruby/struct:") => R::Struct {
                    class: t[13..].into(),
                    fields,
                },
                Some(t) if t.starts_with("!ruby/object:") => R::Object {
                    class: t[13..].into(),
                    ivars: fields,
                },
                Some(t) => return Err(Error::Unsupported(t.into())),
            };
            (anchor, v)
        }
        _ => return Err(Error::InvalidScalar("unexpected job event".into())),
    };
    if let Some(name) = anchor {
        anchors.insert(name, value.clone());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_anonymous_ruby_struct() {
        let doc = "--- !ruby/struct\nuuid: \"abc-123\"\nglobal_id: 42\n";
        let v = decode_job(doc).expect("anonymous !ruby/struct should decode");
        assert_eq!(
            v,
            R::Struct {
                class: String::new(),
                fields: vec![
                    (R::Str("uuid".into()), R::Str("abc-123".into())),
                    (R::Str("global_id".into()), R::Int(42)),
                ],
            }
        );
    }
}
