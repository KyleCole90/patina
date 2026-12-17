//! Qti.convert_questions for single-interaction, plain-text QTI 2 items.
//! Scoring rules and rich prompts require separate conversion.
use super::{attr, child, parse};
use roxmltree::Node;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

fn answer_id(used: &mut HashSet<u32>) -> Result<u32, String> {
    if used.len() >= 100_000 {
        return Err("too many answers".into());
    }
    loop {
        let id = getrandom::u32().map_err(|e| e.to_string())? % 100_000;
        if used.insert(id) {
            return Ok(id);
        }
    }
}

fn plain_text(node: Node<'_, '_>) -> Result<String, String> {
    if node.children().any(|n| n.is_element()) {
        return Err("rich QTI text".into());
    }
    Ok(node
        .text()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" "))
}

fn question(xml: &str) -> Result<Value, String> {
    let doc = parse(xml)?;
    let item = doc.root_element();
    if item.tag_name().name() != "assessmentItem"
        || item
            .children()
            .filter(Node::is_element)
            .any(|n| !matches!(n.tag_name().name(), "responseDeclaration" | "itemBody"))
    {
        return Err("unsupported QTI item or processing rules".into());
    }
    let body = child(item, "itemBody").ok_or("missing itemBody")?;
    let mut parts = body.children().filter(Node::is_element);
    let prompt = parts
        .next()
        .filter(|n| n.tag_name().name() == "p")
        .ok_or("missing paragraph")?;
    let interaction = parts.next().ok_or("missing interaction")?;
    if parts.next().is_some() {
        return Err("compound item body".into());
    }
    let response = attr(interaction, "responseIdentifier")?;
    let declaration = item
        .children()
        .find(|n| {
            n.tag_name().name() == "responseDeclaration"
                && n.attribute("identifier") == Some(response)
        })
        .ok_or("missing response declaration")?;
    let mut correct = vec![];
    if let Some(values) = child(declaration, "correctResponse") {
        for value in values.children().filter(Node::is_element) {
            correct.push(plain_text(value)?);
        }
    }
    let mut used = HashSet::new();
    let mut answers = vec![];
    let kind = match interaction.tag_name().name() {
        "extendedTextInteraction" => {
            for text in correct {
                answers.push(json!({"id":answer_id(&mut used)?,"weight":100,"text":text}));
            }
            if answers.is_empty() {
                "essay_question"
            } else {
                "short_answer_question"
            }
        }
        "choiceInteraction" => {
            let mut count = 0;
            for choice in interaction.children().filter(Node::is_element) {
                if choice.tag_name().name() != "simpleChoice" {
                    return Err("unsupported choice".into());
                }
                let id = attr(choice, "identifier")?;
                let weight = if correct.iter().any(|v| v == id) {
                    count += 1;
                    100
                } else {
                    0
                };
                answers.push(json!({"id":answer_id(&mut used)?,"weight":weight,"migration_id":id,"text":plain_text(choice)?}));
            }
            match count {
                0 => return Err("no matching correct answer".into()),
                1 => "multiple_choice_question",
                _ => "multiple_answers_question",
            }
        }
        tag => return Err(format!("unsupported QTI interaction {tag}")),
    };
    let migration_id = attr(item, "identifier")?
        .replace(':', "-")
        .replace("identifier=", "");
    Ok(
        json!({"answers":answers,"correct_comments":"","incorrect_comments":"","question_text":plain_text(prompt)?,
        "question_name":item.attribute("title"),"migration_id":migration_id,"question_type":kind,"points_possible":1}),
    )
}

pub fn questions(manifest: &str, files: &BTreeMap<String, String>) -> Result<Vec<Value>, String> {
    let doc = parse(manifest)?;
    let resources = child(doc.root_element(), "resources").ok_or("missing resources")?;
    let mut questions = vec![];
    for resource in resources.children().filter(Node::is_element) {
        if attr(resource, "type")?.starts_with("imsqti_item_xmlv2p") {
            let href = attr(resource, "href")?;
            questions.push(question(
                files.get(href).ok_or_else(|| format!("missing {href}"))?,
            )?);
        }
    }
    Ok(questions)
}

#[test]
fn scoring_rules_are_not_silently_discarded() {
    let xml = "<assessmentItem><responseProcessing/></assessmentItem>";
    assert_eq!(
        question(xml).unwrap_err(),
        "unsupported QTI item or processing rules"
    );
}
