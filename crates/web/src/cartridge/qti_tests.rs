use crate::cartridge;
use crate::cartridge::qti::{
    ItemOpts, QtiOpts, convert_assessment_test, convert_item_xml, convert_package,
    convert_qti_12_xml,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read};
use zip::ZipArchive;

fn strip_random_answer_ids(v: &mut Value) {
    match v {
        Value::Object(map) => {
            if let Some(Value::Array(answers)) = map.get_mut("answers") {
                let mut seen = HashSet::new();
                for ans in answers.iter_mut() {
                    if let Some(obj) = ans.as_object_mut() {
                        if let Some(id) = obj.remove("id").and_then(|x| x.as_u64()) {
                            assert!(id < 100_000, "answer id out of range: {id}");
                            assert!(seen.insert(id), "duplicate answer id: {id}");
                        }
                        if let Some(mid) = obj.get("match_id").and_then(|x| x.as_u64()) {
                            if mid < 100_000 {
                                obj.remove("match_id");
                            }
                        }
                    }
                }
            }
            if let Some(Value::Array(matches)) = map.get_mut("matches") {
                for m in matches.iter_mut() {
                    if let Some(obj) = m.as_object_mut() {
                        if let Some(mid) = obj.get("match_id").and_then(|x| x.as_u64()) {
                            if mid < 100_000 {
                                obj.remove("match_id");
                            }
                        }
                    }
                }
            }
            if map.get("question_type").and_then(Value::as_str) == Some("text_only_question") {
                if let Some(mid) = map.get("migration_id").and_then(Value::as_u64) {
                    if mid < 100_000 {
                        map.remove("migration_id");
                    }
                }
            }
            for val in map.values_mut() {
                strip_random_answer_ids(val);
            }
        }
        Value::Array(arr) => {
            for val in arr.iter_mut() {
                strip_random_answer_ids(val);
            }
        }
        _ => {}
    }
}

fn read_zip_to_map(path: &str) -> BTreeMap<String, Vec<u8>> {
    let bytes = std::fs::read(path).unwrap();
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = BTreeMap::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).unwrap();
        if entry.is_dir() {
            continue;
        }
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf).unwrap();
        out.insert(entry.name().unwrap().into_owned(), buf);
    }
    out
}

#[test]
#[ignore = "requires CANVAS_QTI_ITEMS_ORACLE from scripts/jobs-courses/qti_items.rb"]
fn qti_items_match_rails() {
    let log = std::fs::read_to_string(std::env::var("CANVAS_QTI_ITEMS_ORACLE").unwrap()).unwrap();
    let mut count = 0;
    for line in log.lines().filter_map(|s| s.strip_prefix("ITEM ")) {
        let (manifest, xml, mut expected): (String, String, Vec<Value>) =
            serde_json::from_str(line).unwrap();
        let mut actual =
            cartridge::qti::questions(&manifest, &[("item.xml".into(), xml)].into()).unwrap();
        for item in actual.iter_mut().chain(&mut expected) {
            strip_random_answer_ids(item);
        }
        assert_eq!(actual, expected);
        count += 1;
    }
    assert_eq!(count, 5);
}

#[test]
fn qti2_scoring_rules_and_modal_feedback() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<assessmentItem xmlns="http://www.imsglobal.org/xsd/imsqti_v2p1"
  identifier="q_score_1" title="Scored MC">
  <responseDeclaration identifier="RESPONSE" cardinality="single" baseType="identifier">
    <correctResponse><value>B</value></correctResponse>
  </responseDeclaration>
  <outcomeDeclaration identifier="QUE_SCORE" cardinality="single" baseType="float">
    <defaultValue><value>0</value></defaultValue>
  </outcomeDeclaration>
  <outcomeDeclaration identifier="FEEDBACK" cardinality="multiple" baseType="identifier"/>
  <itemBody>
    <p>What is 2 + 2?</p>
    <choiceInteraction responseIdentifier="RESPONSE" maxChoices="1">
      <simpleChoice identifier="A">3</simpleChoice>
      <simpleChoice identifier="B">4</simpleChoice>
    </choiceInteraction>
  </itemBody>
  <responseProcessing>
    <responseCondition>
      <responseIf>
        <match>
          <variable identifier="RESPONSE"/>
          <correct identifier="RESPONSE"/>
        </match>
        <setOutcomeValue identifier="QUE_SCORE"><baseValue baseType="float">5</baseValue></setOutcomeValue>
        <setOutcomeValue identifier="FEEDBACK"><baseValue baseType="identifier">correct_fb</baseValue></setOutcomeValue>
      </responseIf>
      <responseElse>
        <setOutcomeValue identifier="FEEDBACK"><baseValue baseType="identifier">wrong_fb</baseValue></setOutcomeValue>
      </responseElse>
    </responseCondition>
  </responseProcessing>
  <modalFeedback outcomeIdentifier="FEEDBACK" identifier="correct_fb" showHide="show">Nice job!</modalFeedback>
  <modalFeedback outcomeIdentifier="FEEDBACK" identifier="wrong_fb" showHide="show">Try again.</modalFeedback>
</assessmentItem>"#;
    let q = convert_item_xml(xml, &ItemOpts::default());
    assert_eq!(q["question_type"], "multiple_choice_question");
    assert_eq!(q["question_name"], "Scored MC");
    assert_eq!(q["points_possible"], 5);
    assert_eq!(q["correct_comments"], "Nice job!");
    assert_eq!(q["incorrect_comments"], "Try again.");
    let answers = q["answers"].as_array().unwrap();
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0]["weight"], 0);
    assert_eq!(answers[1]["weight"], 100);
}

#[test]
fn qti2_assessment_test_assembly() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<assessmentTest xmlns="http://www.imsglobal.org/xsd/imsqti_v2p1"
  identifier="test_1" title="Midterm">
  <timeLimits maxTime="1800"/>
  <testPart identifier="part1" navigationMode="nonlinear" submissionMode="individual">
    <itemSessionControl maxAttempts="2" showSolution="true"/>
    <assessmentSection identifier="sec1" title="Bank Group" visible="true">
      <selection select="2"/>
      <ordering shuffle="true"/>
      <assessmentItemRef identifier="ref1" href="q1.xml"><weight identifier="SCORE" value="3.0"/></assessmentItemRef>
      <assessmentItemRef identifier="ref2" href="q2.xml"><weight identifier="SCORE" value="3.0"/></assessmentItemRef>
      <assessmentItemRef identifier="ref3" href="q3.xml"><weight identifier="SCORE" value="3.0"/></assessmentItemRef>
    </assessmentSection>
  </testPart>
</assessmentTest>"#;
    let q_list = vec![
        serde_json::json!({"migration_id": "ref1", "question_name": "Q1"}),
        serde_json::json!({"migration_id": "ref2", "question_name": "Q2"}),
        serde_json::json!({"migration_id": "ref3", "question_name": "Q3"}),
    ];
    let out = convert_assessment_test(None, xml, &QtiOpts::default(), &q_list).unwrap();
    assert_eq!(out["title"], "Midterm");
    assert_eq!(out["migration_id"], "test_1");
    assert_eq!(out["time_limit"], 30);
    assert_eq!(out["allowed_attempts"], 2);
    let qs = out["questions"].as_array().unwrap();
    // Visible section with title produces a text_only_question header + the question_group
    assert_eq!(qs.len(), 2);
    assert_eq!(qs[0]["question_type"], "text_only_question");
    assert_eq!(qs[1]["question_type"], "question_group");
    assert_eq!(qs[1]["pick_count"], 2);
    assert_eq!(qs[1]["question_points"], 3.0);
    assert_eq!(qs[1]["questions"].as_array().unwrap().len(), 3);
}

#[test]
fn qti12_native_questestinterop_conversion() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<questestinterop>
  <assessment ident="quiz_12" title="Native 1.2 Quiz">
    <qtimetadata>
      <qtimetadatafield><fieldlabel>cc_maxattempts</fieldlabel><fieldentry>3</fieldentry></qtimetadatafield>
    </qtimetadata>
    <section ident="root_section">
      <item ident="item_12_1" title="Capital">
        <itemmetadata>
          <qtimetadata>
            <qtimetadatafield><fieldlabel>question_type</fieldlabel><fieldentry>multiple_choice_question</fieldentry></qtimetadatafield>
            <qtimetadatafield><fieldlabel>points_possible</fieldlabel><fieldentry>2.0</fieldentry></qtimetadatafield>
          </qtimetadata>
        </itemmetadata>
        <presentation>
          <material><mattext texttype="text/html">&lt;p&gt;Capital of France?&lt;/p&gt;</mattext></material>
          <response_lid ident="response1" rcardinality="Single">
            <render_choice>
              <response_label ident="a1"><material><mattext>Paris</mattext></material></response_label>
              <response_label ident="a2"><material><mattext>Lyon</mattext></material></response_label>
            </render_choice>
          </response_lid>
        </presentation>
        <resprocessing>
          <outcomes><decvar maxvalue="100" minvalue="0" varname="SCORE" vartype="Decimal"/></outcomes>
          <respcondition continue="No">
            <conditionvar><varequal respident="response1">a1</varequal></conditionvar>
            <setvar action="Set" varname="SCORE">100</setvar>
          </respcondition>
        </resprocessing>
      </item>
    </section>
  </assessment>
</questestinterop>"#;
    let (qs, asms) = convert_qti_12_xml(xml, "quiz.xml", &QtiOpts::default()).unwrap();
    assert_eq!(qs.len(), 1);
    assert_eq!(qs[0]["question_type"], "multiple_choice_question");
    assert_eq!(qs[0]["points_possible"], 2.0);
    assert_eq!(qs[0]["answers"][0]["weight"], 100);
    assert_eq!(qs[0]["answers"][1]["weight"], 0);
    assert_eq!(asms.len(), 1);
    assert_eq!(asms[0]["migration_id"], "quiz_12");
    assert_eq!(asms[0]["allowed_attempts"], 3);
}

#[test]
#[ignore = "requires CANVAS_QTI_FULL_ORACLE and CANVAS_QTI_ORACLE from slot 14"]
fn qti_full_parity_with_rails() {
    let full_log = std::fs::read_to_string(std::env::var("CANVAS_QTI_FULL_ORACLE").unwrap()).unwrap();
    let mut item_count = 0usize;
    let mut item_diffs = Vec::new();
    for line in full_log.lines().filter_map(|l| l.strip_prefix("QTI2_ITEM ")) {
        let (name, flavor, xml, mut expected): (String, Option<String>, String, Value) =
            serde_json::from_str(line).unwrap();
        let opts = ItemOpts {
            flavor,
            ..Default::default()
        };
        let mut actual = convert_item_xml(&xml, &opts);
        strip_random_answer_ids(&mut actual);
        strip_random_answer_ids(&mut expected);
        if actual != expected {
            item_diffs.push(format!("QTI2_ITEM {name}:\n  ACTUAL:   {actual}\n  EXPECTED: {expected}"));
        }
        item_count += 1;
    }

    let mut test_count = 0usize;
    let mut test_diffs = Vec::new();
    for line in full_log.lines().filter_map(|l| l.strip_prefix("QTI2_TEST ")) {
        let (manifest_xml, test_xml, mut expected): (String, String, Vec<Value>) =
            serde_json::from_str(line).unwrap();
        let files: BTreeMap<String, String> = [("test.xml".into(), test_xml)].into();
        let mut actual =
            cartridge::qti::convert_assessments(&manifest_xml, &files, &QtiOpts::default(), &[])
                .unwrap();
        for a in actual.iter_mut().chain(expected.iter_mut()) {
            strip_random_answer_ids(a);
        }
        if actual != expected {
            test_diffs.push(format!(
                "QTI2_TEST:\n  ACTUAL:   {}\n  EXPECTED: {}",
                serde_json::to_string(&actual).unwrap(),
                serde_json::to_string(&expected).unwrap()
            ));
        }
        test_count += 1;
    }

    // Check qti_2_1.zip & plain_qti.zip against qti_oracle.log
    let oracle_log = std::fs::read_to_string(std::env::var("CANVAS_QTI_ORACLE").unwrap()).unwrap();
    let fixture_root = std::env::var("CANVAS_QTI_FIXTURES").unwrap();
    let mut zip_diffs = Vec::new();
    if let Some(line) = oracle_log.lines().find_map(|l| l.strip_prefix("QTI2_ZIP ")) {
        let mut expected: Value = serde_json::from_str(line).unwrap();
        let files = read_zip_to_map(&format!("{fixture_root}/qti_2_1.zip"));
        let mut actual = convert_package(&files, None, None, false).unwrap();
        strip_random_answer_ids(&mut actual);
        strip_random_answer_ids(&mut expected);
        let aq_act = actual["assessment_questions"]["assessment_questions"].as_array_mut().unwrap();
        let aq_exp = expected["assessment_questions"]["assessment_questions"].as_array_mut().unwrap();
        for q in aq_act.iter_mut().chain(aq_exp.iter_mut()) {
            if let Some(obj) = q.as_object_mut() {
                obj.remove("question_bank_migration_id");
                if obj.get("question_bank_name") == Some(&Value::Null) {
                    obj.remove("question_bank_name");
                }
            }
        }
        if aq_act != aq_exp {
            zip_diffs.push(format!(
                "QTI2_ZIP questions:\n  ACTUAL:   {}\n  EXPECTED: {}",
                serde_json::to_string(&aq_act).unwrap(),
                serde_json::to_string(&aq_exp).unwrap()
            ));
        }
    }
    if let Some(line) = oracle_log.lines().find_map(|l| l.strip_prefix("QTI12_ZIP ")) {
        let mut expected: Value = serde_json::from_str(line).unwrap();
        let files = read_zip_to_map(&format!("{fixture_root}/plain_qti.zip"));
        let mut actual = convert_package(&files, None, None, false).unwrap();
        strip_random_answer_ids(&mut actual);
        strip_random_answer_ids(&mut expected);
        let act_qs = actual["assessment_questions"]["assessment_questions"].as_array_mut().unwrap();
        let exp_qs = expected["assessment_questions"]["assessment_questions"].as_array_mut().unwrap();
        if act_qs.len() != exp_qs.len() {
            zip_diffs.push(format!("QTI12_ZIP count: actual={} expected={}", act_qs.len(), exp_qs.len()));
        } else {
            for (i, (a, e)) in act_qs.iter_mut().zip(exp_qs.iter_mut()).enumerate() {
                // QTIMigrationTool generates a random UUID bank id per run
                a.as_object_mut().unwrap().remove("question_bank_migration_id");
                e.as_object_mut().unwrap().remove("question_bank_migration_id");
                if a != e {
                    zip_diffs.push(format!("QTI12_ZIP q[{i}]:\n  ACTUAL:   {a}\n  EXPECTED: {e}"));
                }
            }
        }
        let act_asms = &actual["assessments"]["assessments"];
        let exp_asms = &expected["assessments"]["assessments"];
        if act_asms != exp_asms {
            zip_diffs.push(format!("QTI12_ZIP assessments:\n  ACTUAL:   {act_asms}\n  EXPECTED: {exp_asms}"));
        }
    }

    assert!(item_count >= 15, "expected >=15 QTI2_ITEMs, got {item_count}");
    assert_eq!(test_count, 1, "expected 1 QTI2_TEST");
    if !item_diffs.is_empty() || !test_diffs.is_empty() || !zip_diffs.is_empty() {
        panic!(
            "QTI parity diffs (items={}, tests={}, zips={}):\n{}\n{}\n{}",
            item_diffs.len(),
            test_diffs.len(),
            zip_diffs.len(),
            item_diffs.join("\n"),
            test_diffs.join("\n"),
            zip_diffs.join("\n"),
        );
    }
}
