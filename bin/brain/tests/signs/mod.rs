//! The signs that a page may be wrong, and what somebody said of them.

use serde_json::json;

use super::*;

const OAKUM: &str = "knowledge/boats/oakum.md";

fn targets(listed: &Value) -> Vec<&str> {
    let signs = listed["signs"].as_array().unwrap().iter();
    signs.map(|sign| sign["target"].as_str().unwrap()).collect()
}

#[test]
fn a_sign_that_somebody_judged_is_listed_no_more_until_its_paragraph_changes() {
    let home = in_git(GOOD);
    let text = format!("{NOTE}\nOf [[tar]].\n\nOf [[pitch]].\n");
    home.write(OAKUM, &text);
    home.commit_at("2031-02-03T12:00:00Z", "Of oakum");
    let serving = home.serve();

    let listed = home.call("sign_list", &json!({}));
    assert_eq!(targets(&listed), ["tar", "pitch"]);
    let tar = &listed["signs"][0];
    assert_eq!(
        (&tar["kind"], &tar["since"]),
        (&json!("gone"), &json!("2031-02-03"))
    );
    assert_eq!(
        (&tar["page"]["path"], &tar["line"]),
        (&json!(OAKUM), &json!(7))
    );
    let said = home.brain(&["signs"]);
    let id = tar["id"].as_str().unwrap();
    holds(
        &said,
        &[
            &format!("{OAKUM}:7  since 2031-02-03  ({id})"),
            "> Of [[tar]].",
        ],
    );

    let left = home.json(&["signs", "--holds", id, "--by", "Birch"]);
    assert_eq!(targets(&left), ["pitch"]);
    let pitch = left["signs"][0]["id"].as_str().unwrap();
    assert!(targets(&home.json(&["signs", "--holds", pitch])).is_empty());
    let file = home.config().join("data/signs.json");
    let kept = || -> Value { serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap() };
    let known = kept();
    assert_eq!(
        (&known["judged"][0]["by"], &known["judged"][1]["by"]),
        (&json!("Birch"), &json!("Robin"))
    );
    assert!(known["judged"][0]["at"].is_string());
    let (_, err, code) = home.run(&["signs", "--holds", "nothing"]);
    assert_eq!(code, 1);
    holds(&err, &["no page has the sign nothing now"]);

    // Another server knows it, and an edit elsewhere brings nothing back.
    drop(serving);
    let _serving = home.serve();
    let text = text.replace("\nOf [[tar]]", "\nMore.\n\nOf [[tar]]");
    home.write(OAKUM, &text);
    assert!(targets(&home.json(&["signs"])).is_empty());
    home.write(OAKUM, &text.replace("Of [[tar]]", "Much of [[tar]]"));
    let listed = home.json(&["signs"]);
    assert_eq!(targets(&listed), ["tar"]);

    // What was judged of a sign that is gone goes when the file is written.
    home.json(&[
        "signs",
        "--holds",
        listed["signs"][0]["id"].as_str().unwrap(),
    ]);
    let known = kept();
    let judged = known["judged"].as_array().unwrap().iter();
    let ids: Vec<&Value> = judged.map(|it| &it["id"]).collect();
    assert_eq!(ids, [&json!(pitch), &listed["signs"][0]["id"]]);
}

#[test]
fn a_file_of_judged_signs_that_does_not_read_is_told_of_and_left_as_it_is() {
    let home = in_git(GOOD);
    home.write(OAKUM, &format!("{NOTE}\nOf [[tar]].\n"));
    let _serving = home.serve();
    let file = home.config().join("data/signs.json");
    std::fs::write(&file, "{\"judged\": [").unwrap();

    let listed = home.json(&["signs"]);
    assert_eq!(targets(&listed), ["tar"]);
    holds(
        listed["fault"].as_str().unwrap(),
        &["signs.json", "does not read"],
    );
    holds(&home.brain(&["signs"]), &["does not read"]);
    let id = listed["signs"][0]["id"].as_str().unwrap();
    let (_, err, code) = home.run(&["signs", "--holds", id]);
    assert_eq!(code, 1);
    holds(&err, &["does not read"]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"judged\": [");

    std::fs::remove_file(&file).unwrap();
    assert!(targets(&home.json(&["signs", "--holds", id])).is_empty());
}

#[test]
fn what_was_judged_of_a_page_stays_while_that_page_does_not_read() {
    let home = in_git(GOOD);
    let text = format!("{NOTE}\nOf [[tar]].\n");
    home.write(OAKUM, &text);
    home.write(
        "knowledge/boats/hemp.md",
        &format!("{NOTE}\nOf [[pitch]].\n"),
    );
    let _serving = home.serve();
    let listed = home.json(&["signs"]);
    assert_eq!(targets(&listed), ["pitch", "tar"]);
    let id = |at: usize| listed["signs"][at]["id"].as_str().unwrap();
    home.json(&["signs", "--holds", id(1)]);

    std::fs::write(home.pages().join(OAKUM), b"\xff").unwrap();
    let left = home.json(&["signs", "--holds", id(0)]);
    assert_eq!(
        left["unseen"],
        json!([format!("{OAKUM} is not UTF-8 text (line 1)")])
    );
    holds(
        &home.brain(&["signs"]),
        &[&format!("not looked at: {OAKUM} is not")],
    );
    home.write(OAKUM, &text);
    let left = home.json(&["signs"]);
    assert!(
        targets(&left).is_empty() && left.get("unseen").is_none(),
        "{left}"
    );
}
