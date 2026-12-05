#[test]
fn message_references_match_the_reference_order() {
    let messages = rhoella::parse(
        "main = { other.attr } and { third }\nother = x\nthird = y\npick = { $n -> [one] { other } *[other] { third } }",
    )
    .expect("parse");
    let main = messages.iter().find(|m| m.id == "main").expect("main");
    assert_eq!(main.references, vec!["other", "third"]);

    let pick = messages.iter().find(|m| m.id == "pick").expect("pick");
    assert_eq!(pick.references, vec!["other", "third"]);
}
