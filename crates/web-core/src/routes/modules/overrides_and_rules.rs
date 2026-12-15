//! The part of `routes::modules::overrides_and_rules` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/modules/overrides_and_rules.rs.

use canvas_db::modules_rows as mdb;

pub fn cr_percent_from_points(points: Option<f64>, points_possible: Option<f64>) -> Option<f64> {
    let pts = points?;
    let pp = points_possible.unwrap_or(0.0);
    if pp != 0.0 {
        Some(pts / pp)
    } else {
        Some(pts / 100.0)
    }
}

pub fn cr_scoring_range_contains(sr: &mdb::ScoringRangeRow, score: f64) -> bool {
    if sr.lower_bound.is_some_and(|lb| lb > score) {
        return false;
    }
    let at_100 = (score * 100.0).round() as i64 == 100;
    if let Some(ub) = sr.upper_bound {
        if at_100 && (ub * 100.0).round() as i64 == 100 {
            if ub < score {
                return false;
            }
        } else if ub <= score {
            return false;
        }
    }
    true
}

pub fn cr_matching_range_ids(ranges: &[mdb::ScoringRangeRow], score: f64) -> Vec<i64> {
    let at_100 = (score * 100.0).round() as i64 == 100;
    let matching: Vec<&mdb::ScoringRangeRow> = ranges
        .iter()
        .filter(|sr| cr_scoring_range_contains(sr, score))
        .collect();
    if at_100 {
        matching
            .into_iter()
            .min_by(|a, b| {
                let a_nil = if a.lower_bound.is_none() { 1 } else { 0 };
                let b_nil = if b.lower_bound.is_none() { 1 } else { 0 };
                a_nil
                    .cmp(&b_nil)
                    .then_with(|| {
                        let al = -a.lower_bound.unwrap_or(0.0);
                        let bl = -b.lower_bound.unwrap_or(0.0);
                        al.total_cmp(&bl)
                    })
                    .then_with(|| a.position.cmp(&b.position))
            })
            .map(|sr| vec![sr.id])
            .unwrap_or_default()
    } else {
        matching.into_iter().map(|sr| sr.id).collect()
    }
}
