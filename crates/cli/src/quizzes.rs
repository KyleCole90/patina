//! Audit exports use the question-specific answer codecs from Canvas.
//! Load only the serializers, never the ActiveRecord submission models.
use crate::Result;
use md5::{Digest, Md5};
use sqlx::PgPool;
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::Instant,
};

const ANSWERS: &str = r##"
require "active_support/all"
require "zeitwerk"
require "json"
module Quizzes
  class QuizQuestion
  end
end
require_relative "app/models/quizzes/quiz_question/answer_serializers"
serializers = Quizzes::QuizQuestion::AnswerSerializers
loader = Zeitwerk::Loader.new
loader.push_dir("app/models/quizzes/quiz_question/answer_serializers", namespace: serializers)
loader.setup
quiz, snapshots = JSON.parse(STDIN.read)
def decode(text)
  YAML.safe_load(text, permitted_classes: [Symbol, Date, Time, ActiveSupport::HashWithIndifferentAccess])
end
questions = decode(quiz) || []
events = snapshots.filter_map do |id,created,data|
  answers = decode(data).stringify_keys
  ids = answers.keys.filter_map { |key| key[/^question_(\d+)/, 1] }
  values = questions.filter_map do |question|
    q = question.symbolize_keys
    next unless ids.include?(q[:id].to_s)
    serializer = serializers.serializer_for(q)
    serializer.override_question_data(q)
    {quiz_question_id: q[:id].to_s, answer: serializer.deserialize(answers, full: true)}
  end
  next if values.empty?
  {id: nil, attempt: answers["attempt"]&.to_i, event_type: "question_answered",
   quiz_submission_id: id, event_data: values, created_at: created, client_timestamp: nil, root_account_id: nil}
end
STDOUT.write(events.to_json)
"##;

pub async fn dump(pool: &PgPool, args: &str) -> Result<()> {
    let (raw, path) = args.split_once(',').ok_or("Missing path to output file.")?;
    let line = "*".repeat(80);
    println!(
        "{line}\n{}\nExtracting events from snapshots of quiz submission {raw}...",
        "-".repeat(80)
    );
    let start = Instant::now();
    let id = raw.parse::<i64>()?;
    let (attempt, quiz): (Option<i32>, Option<String>) =
        sqlx::query_as("SELECT attempt,quiz_data FROM quiz_submissions WHERE id=$1")
            .bind(id)
            .fetch_one(pool)
            .await?;
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT quiz_submission_id,to_char(created_at,'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'),data
         FROM quiz_submission_snapshots WHERE quiz_submission_id=$1 AND attempt IS NOT DISTINCT FROM $2
         ORDER BY created_at,id")
        .bind(id).bind(attempt).fetch_all(pool).await?;
    let mut command = Command::new("bundle")
        .args(["exec", "ruby", "-e", ANSWERS])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let input = serde_json::to_vec(&(quiz.unwrap_or_else(|| "[]".into()), rows))?;
    let sent = command.stdin.take().unwrap().write_all(&input);
    let out = command.wait_with_output()?;
    sent?;
    if !out.status.success() {
        return Err("unable to extract quiz answers".into());
    }
    let count = serde_json::from_slice::<Vec<serde_json::Value>>(&out.stdout)?.len();
    let bytes = out.stdout.len();
    println!("\tNumber of events extracted: {count}");
    println!(
        "\tExtraction finished in {:.0} milliseconds.",
        start.elapsed().as_secs_f64() * 1000.0
    );
    println!("Creating a JSON dump of the snapshot events to {path}...");
    fs::write(path, &out.stdout)?;
    println!("\tBlob size: {bytes}b ({}K)", bytes / 1000);
    println!("\tBlob signature: {:x}", Md5::digest(&out.stdout));
    println!("Done. Bye!\n{line}");
    Ok(())
}

// The rake transaction rolls back when it reads the undefined local
// variable "events". Count the same snapshots without firing insert hooks.
pub async fn generate(pool: &PgPool, arg: Option<&str>) -> Result<()> {
    let quiz = arg.and_then(|s| s.split(',').next()?.trim().parse::<i64>().ok());
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM quiz_submission_snapshots s
         JOIN quiz_submissions q ON q.id=s.quiz_submission_id WHERE q.quiz_id=$1",
    )
    .bind(quiz)
    .fetch_one(pool)
    .await?;
    println!("Generating {count} events...");
    Err("rake aborted!\nNameError: undefined local variable or method 'events' for main (NameError)".into())
}
