//! What an app asks the server for, so that it draws the whole brain.

use std::io::{Read, Write};

use serde_json::json;

use super::*;

const TEA: &str = "---\nkind: note\nsummary: \"Of tea\"\naliases: [\"Cha\"]\n\
                   updated: 2031-02-03\n---\n# Tea\n\nSee [[water]].\n";

impl Home {
    /// What the server answers to a command.
    pub(super) fn call(&self, command: &str, asked: &Value) -> Value {
        let (head, body) = self.answers(command, asked);
        assert!(head.starts_with("HTTP/1.1 200"), "{head}\n{body}");
        body
    }

    /// The code of the error that `command` answers with.
    pub(super) fn refusal(&self, command: &str, asked: &Value) -> String {
        let (head, body) = self.answers(command, asked);
        let code = [&body["code"], &body["error"]["code"]];
        let code = code.into_iter().find_map(Value::as_str);
        code.unwrap_or_else(|| panic!("{head}\n{body}")).to_owned()
    }

    fn answers(&self, command: &str, asked: &Value) -> (String, Value) {
        let at = std::fs::read_to_string(self.config().join("data/listen")).unwrap();
        let (at, asked) = (at.trim(), asked.to_string());
        let mut stream = std::net::TcpStream::connect(at).unwrap();
        write!(
            stream,
            "POST /api/call/{command} HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{asked}",
            asked.len()
        )
        .unwrap();
        let mut said = String::new();
        stream.read_to_string(&mut said).unwrap();
        let (head, body) = said.split_once("\r\n\r\n").unwrap();
        (head.to_owned(), serde_json::from_str(body).unwrap())
    }

    /// What changed after `mark`, once `is_there` finds it told.
    fn synced(&self, mark: &Value, is_there: impl Fn(&Value) -> bool) -> Value {
        let started = Instant::now();
        loop {
            let next = self.call("page_sync", &json!({ "after": mark }));
            if is_there(&next) {
                return next;
            }
            assert!(started.elapsed() < PATIENCE, "{next}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn an_app_keeps_the_pages_by_asking_for_what_changed() {
    let home = in_git(&[
        ("knowledge/drinks/tea.md", TEA),
        ("knowledge/drinks/water.md", NOTE),
    ]);
    let serving = home.serve();
    let nothing = json!({"index": "", "change": 0});
    let first = home.synced(&nothing, |said| {
        said["pages"].as_array().unwrap().len() == 2 && said["partial"].is_null()
    });
    assert_eq!(
        (&first["is_whole"], &first["has_more"]),
        (&json!(true), &json!(false))
    );
    let mut pages = first["pages"].as_array().unwrap().iter();
    let tea = (pages.find(|page| page["page"]["path"] == "knowledge/drinks/tea.md")).unwrap();
    assert_eq!(tea["page"]["title"], "Tea");
    assert_eq!(tea["aliases"], json!(["Cha"]));
    assert_eq!(tea["updated"], "2031-02-03");
    assert_eq!(tea["links"], json!(["knowledge/drinks/water.md"]));
    assert!(tea["modified"].as_u64().unwrap() > 0);

    // The page that links to it changed too: its link leads nowhere now. Asked
    // at once, as an app does, which asks again only for the rest of a
    // partial answer.
    let is_all = |said: &Value| said["partial"].is_null();
    home.remove("knowledge/drinks/water.md");
    let next = home.synced(&first["mark"], is_all);
    assert_eq!(
        (&next["is_whole"], &next["gone"]),
        (&json!(false), &json!(["knowledge/drinks/water.md"]))
    );
    assert_eq!(next["pages"].as_array().unwrap().len(), 1, "{next}");
    assert_eq!(next["pages"][0]["links"], json!([]));

    let after = home.synced(&next["mark"], |_| true);
    assert_eq!(
        (&after["pages"], &after["gone"]),
        (&json!([]), &json!([])),
        "nothing is told twice"
    );

    let days = home.call("day_list", &json!({}));
    let [day] = days["days"].as_array().unwrap().as_slice() else {
        panic!("{days}");
    };
    assert_eq!(
        day["pages"],
        json!(["knowledge/drinks/tea.md", "knowledge/drinks/water.md"])
    );
    assert_eq!(home.call("filed_list", &json!({})), json!({"filed": []}));

    // One removed while no server ran is told by the first answer, too.
    drop(serving);
    home.remove("knowledge/drinks/tea.md");
    let _serving = home.serve_at_once();
    let last = home.synced(&after["mark"], is_all);
    assert_eq!(last["gone"], json!(["knowledge/drinks/tea.md"]));
}
