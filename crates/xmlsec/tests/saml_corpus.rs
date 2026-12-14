//! `SAML2::Response#validate` verdicts from the saml2 gem and libxmlsec1:
//! signed, encrypted, tampered, expired and wrapped (XSW) responses.

use canvas_xmlsec::keys::{Certificate, PublicKey, rsa_private_key_from_pem};
use canvas_xmlsec::saml::{self, AttrValue, Idp, Sp};
use canvas_xmlsec::schema::parse_xs_datetime;
use serde_json::Value;

fn strs(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect()
}

fn attr_json(v: &AttrValue) -> Value {
    match v {
        AttrValue::Str(s) | AttrValue::Date(s) => Value::String(s.clone()),
        AttrValue::Bool(b) => Value::Bool(*b),
        AttrValue::Nil => Value::Null,
        AttrValue::Time(_) => Value::String("time".into()),
        AttrValue::List(l) => Value::Array(l.iter().map(attr_json).collect()),
    }
}

#[test]
fn matches_saml2_gem() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("fixtures/saml_cases.json")).unwrap();
    let mut failed = Vec::new();
    for c in &cases {
        let name = c["name"].as_str().unwrap();
        let idp = Idp {
            entity_id: Some("https://idp.example.com/idp".into()),
            certs: strs(&c["idp_certs"]).iter().map(|b| Certificate::from_base64(b).unwrap()).collect(),
            keys: strs(&c["idp_keys"]).iter().map(|p| PublicKey::from_pem(p).unwrap()).collect(),
            fingerprints: strs(&c["idp_fingerprints"]),
        };
        let sp = Sp {
            entity_id: "http://canvas.example.com/saml2".into(),
            private_keys: strs(&c["sp_keys"]).iter().map(|p| rsa_private_key_from_pem(p).unwrap()).collect(),
            encryption_certs: Vec::new(),
        };
        let now = parse_xs_datetime(c["time"].as_str().unwrap()).unwrap();
        let xml = c["xml"].as_str().unwrap();
        if saml::message_kind(xml).is_err() {
            if name != "doctype" {
                failed.push(format!("{name}: does not parse"));
            }
            continue;
        }
        let v = match saml::validate_response(xml, &sp, &idp, now, Some(now), c["ignore_audience"].as_bool().unwrap()) {
            Ok(v) => v,
            Err(e) => {
                failed.push(format!("{name}: raised {e:?}"));
                continue;
            }
        };
        let want: Vec<String> = strs(&c["errors"]);
        let same = if want.is_empty() || v.errors.is_empty() {
            want.is_empty() == v.errors.is_empty()
        } else if want[0].contains(": ERROR: ") || want[0].starts_with("response is not successful") {
            v.errors[0].contains(": ERROR: ") == want[0].contains(": ERROR: ")
        } else {
            want[0] == v.errors[0]
        };
        if !same {
            failed.push(format!("{name}: want {want:?} got {:?}", v.errors));
            continue;
        }
        let d = saml::response_data(&v.xml).unwrap();
        let got_nid = d.name_id.as_ref().map(|n| n.id.clone());
        if got_nid.as_deref() != c["name_id"].as_str() {
            failed.push(format!("{name}: name_id want {:?} got {got_nid:?}", c["name_id"]));
        }
        if c["session_index"].as_str() != d.session_index.as_deref() {
            failed.push(format!("{name}: session_index want {:?} got {:?}", c["session_index"], d.session_index));
        }
        if let Some(want_attrs) = c["attributes"].as_object() {
            let got: serde_json::Map<String, Value> = d.attributes.unwrap_or_default().iter().map(|(k, v)| (k.clone(), attr_json(v))).collect();
            if &got != want_attrs {
                failed.push(format!("{name}: attributes want {want_attrs:?} got {got:?}"));
            }
        }
    }
    assert!(failed.is_empty(), "{} of {} differ:\n{}", failed.len(), cases.len(), failed.join("\n"));
}
