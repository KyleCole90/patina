//! Outcome CSVs have a variable-width suffix of point/description pairs.
use super::csv::Row;
use std::collections::HashMap;

pub(super) fn headers(row: &Row) -> Result<Vec<&str>, String> {
    let all: Vec<_> = row.iter().map(|v| v.as_deref().unwrap_or("")).collect();
    let end = all
        .iter()
        .position(|s| *s == "ratings")
        .unwrap_or(all.len());
    let extra: Vec<_> = all
        .iter()
        .skip(end + 1)
        .filter(|s| !s.trim().is_empty())
        .collect();
    if !extra.is_empty() {
        return Err(format!("Invalid fields after ratings: {extra:?}"));
    }
    let main = &all[..end];
    let required = ["title", "vendor_guid", "object_type"];
    let missing: Vec<_> = required.iter().filter(|s| !main.contains(s)).collect();
    if !missing.is_empty() {
        return Err(format!("Missing required fields: {missing:?}"));
    }
    let optional = [
        "canvas_id",
        "course_id",
        "description",
        "friendly_description",
        "display_name",
        "parent_guids",
        "calculation_method",
        "calculation_int",
        "mastery_points",
        "workflow_state",
    ];
    let invalid: Vec<_> = main
        .iter()
        .filter(|s| !required.contains(s) && !optional.contains(s))
        .collect();
    if !invalid.is_empty() {
        return Err(format!("Invalid fields: {invalid:?}"));
    }
    Ok(main.to_vec())
}
pub(super) struct Record<'a> {
    pub fields: HashMap<&'a str, &'a str>,
    pub ratings: Vec<(f64, &'a str)>,
    pub mastery: Option<f64>,
}
impl<'a> Record<'a> {
    pub fn get(&self, k: &str) -> Option<&'a str> {
        self.fields.get(k).copied().filter(|v| !v.trim().is_empty())
    }
    pub fn value(&self, k: &str) -> &'a str {
        self.get(k).unwrap_or_default()
    }
    pub fn parse(headers: &[&'a str], row: &'a Row) -> Result<Self, String> {
        let mut o = Self {
            fields: headers
                .iter()
                .copied()
                .zip(row)
                .filter_map(|(k, v)| v.as_deref().map(|v| (k, v)))
                .collect(),
            ratings: Vec::new(),
            mastery: None,
        };
        let number = |v: &str, name: &str| {
            v.trim()
                .replace(',', "")
                .parse::<f64>()
                .ok()
                .filter(|f| f.is_finite())
                .ok_or_else(|| format!("Invalid value for {name}: \"{v}\""))
        };
        let rest = &row[headers.len()..];
        let end = rest.iter().rposition(Option::is_some).map_or(0, |n| n + 1);
        for (idx, pair) in rest[..end].chunks(2).enumerate() {
            let i = idx + 1;
            let v = pair[0]
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| format!("Points for rating tier {i} not present"))?;
            let points = number(v, &format!("rating tier {i} threshold"))?;
            if let Some(&(prior, _)) = o.ratings.last()
                && prior < points
            {
                return Err(format!(
                    "Points for tier {i} must be less than points for prior tier ({points:?} is greater than {prior:?})"
                ));
            }
            o.ratings.push((
                points,
                pair.get(1).and_then(Option::as_deref).unwrap_or_default(),
            ));
        }
        o.mastery = o
            .get("mastery_points")
            .map(|v| number(v, "mastery points"))
            .transpose()?;
        if o.value("friendly_description").chars().count() > 255 {
            return Err("Friendly description is too long (maximum is 255 characters)".into());
        }
        for field in ["vendor_guid", "title"] {
            if o.get(field).is_none() {
                return Err(format!("The \"{field}\" field is required"));
            }
        }
        if o.value("vendor_guid").contains(char::is_whitespace) {
            return Err("The \"vendor_guid\" field must have no spaces".into());
        }
        if !matches!(o.value("workflow_state"), "" | "active" | "deleted") {
            return Err("\"workflow_state\" must be either \"active\" or \"deleted\"".into());
        }
        match o.value("object_type") {
            "group" => {
                let mut invalid: Vec<_> = ["calculation_method", "calculation_int"]
                    .into_iter()
                    .filter(|k| o.get(k).is_some())
                    .collect();
                if !o.ratings.is_empty() {
                    invalid.push("ratings")
                }
                if !invalid.is_empty() {
                    return Err(format!("Invalid fields for a group: {invalid:?}"));
                }
            }
            "outcome" if o.get("course_id").is_some() => {
                return Err("Invalid fields for an outcome: [\"course_id\"]".into());
            }
            "outcome" => {}
            other => return Err(format!("Invalid object_type: \"{other}\"")),
        }
        Ok(o)
    }
}
