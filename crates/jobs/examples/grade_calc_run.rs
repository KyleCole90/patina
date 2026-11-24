//! CLI driver for the `GradeCalculator` differential test against Rails.
//! Usage:
//!   DATABASE_URL=... grade_calc_run <course_id> <user_id1,user_id2,...> [grading_period_id]

use canvas_db::grade_calculator::{
    RecomputeOptions, late_policy_points_deducted, late_policy_points_for_missing,
    recompute_final_score,
};
use chrono::Utc;
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--late-policy") {
        // args: --late-policy enabled deduction interval min_enabled min_pct score possible late_secs grading_type missing_ded
        let enabled: bool = args[2].parse().unwrap();
        let deduction: f64 = args[3].parse().unwrap();
        let interval = &args[4];
        let min_enabled: bool = args[5].parse().unwrap();
        let min_pct: f64 = args[6].parse().unwrap();
        let score: Option<f64> = if args[7] == "nil" {
            None
        } else {
            Some(args[7].parse().unwrap())
        };
        let possible: f64 = args[8].parse().unwrap();
        let late_secs: f64 = args[9].parse().unwrap();
        let gtype = &args[10];
        let missing_ded: f64 = args[11].parse().unwrap();
        let pd = late_policy_points_deducted(
            enabled,
            deduction,
            interval,
            min_enabled,
            min_pct,
            score,
            possible,
            late_secs,
            gtype,
        );
        let pfm = late_policy_points_for_missing(missing_ded, possible, gtype);
        println!("{pd:.10} {pfm:.10}");
        return;
    }

    let db_url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let course_id: i64 = args[1].parse().expect("course_id");
    let user_ids: Vec<i64> = args[2]
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<i64>().expect("user_id"))
        .collect();
    let grading_period_id: Option<i64> = args.get(3).and_then(|s| s.parse::<i64>().ok());

    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&db_url)
        .await
        .expect("connect");

    let opts = RecomputeOptions {
        grading_period_id,
        ..Default::default()
    };
    recompute_final_score(&pool, &user_ids, course_id, Utc::now().naive_utc(), opts)
        .await
        .expect("recompute_final_score");
}
