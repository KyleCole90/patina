use crate::cartridge;

#[test]
#[ignore = "requires CANVAS_QTI_ITEMS_ORACLE from scripts/jobs-courses/qti_items.rb"]
fn qti_items_match_rails() {
    use serde_json::Value;
    let log = std::fs::read_to_string(std::env::var("CANVAS_QTI_ITEMS_ORACLE").unwrap()).unwrap();
    let mut count = 0;
    for line in log.lines().filter_map(|s| s.strip_prefix("ITEM ")) {
        let (manifest, xml, mut expected): (String, String, Vec<Value>) =
            serde_json::from_str(line).unwrap();
        let mut actual =
            cartridge::qti::questions(&manifest, &[("item.xml".into(), xml)].into()).unwrap();
        for item in actual.iter_mut().chain(&mut expected) {
            let mut seen = std::collections::HashSet::new();
            for answer in item["answers"].as_array_mut().unwrap() {
                let id = answer
                    .as_object_mut()
                    .unwrap()
                    .remove("id")
                    .unwrap()
                    .as_u64()
                    .unwrap();
                assert!(id < 100_000 && seen.insert(id));
            }
        }
        assert_eq!(actual, expected);
        count += 1;
    }
    assert_eq!(count, 5);
}
