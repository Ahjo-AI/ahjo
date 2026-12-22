//! The state directory: strict reads, broken links, selectors, comments and
//! layouts.

use std::path::PathBuf;

use ahjo_relay_engine::{Error, Store};
use ahjo_relay_model::Relay;

const HELLO: &str = r#"schema = 9
id = "msn_hello"
slug = "hello"
title = "Hello"
rev = 1

[[input_card]]
id = "inp_hello"
title = "Hello"
goal = "Return the supplied input"

[[step]]
id = "fmn_work"
formation = "solo"
title = "Work"
node = "rig/linux"
[step.brief]
goal = "Return a short result using the supplied output contract."
[[step.input]]
id = "port_in"
label = "Input"
[[step.output]]
id = "port_out"
label = "Result"
[[step.seat]]
id = "seat_work"
label = "Worker"
agent = "builder"
harness = "openai-codex"
model = "default" # harness default
effort = "medium"

[[end]]
id = "end_done"
title = "Done"
outcome = "done"

[[wire]]
id = "edge_start"
from = "inp_hello:out"
to = "fmn_work:port_in"

[[wire]]
id = "edge_done"
from = "fmn_work:port_out"
to = "end_done:in"
"#;

/// A scratch state directory, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir()
            .join(format!("ahjo-64-store-{name}-{}", std::process::id()))
            .join("relays");
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["relays", "comments", "layout"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        Scratch(dir)
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.0.join(path), text).unwrap();
    }

    fn store(&self) -> Store {
        Store::new(&self.0)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

fn code(result: Result<Relay, Error>) -> String {
    result.unwrap_err().code
}

#[test]
fn the_contracts_minimal_relay_loads_with_an_environment() {
    let relay = Relay::parse(HELLO).unwrap();
    assert_eq!(relay.steps[0].node, "rig/linux");
    assert_eq!(relay.steps[0].seats[0].agent, "builder");
    assert_eq!(relay.card_name("fmn_work"), "Work");
}

#[test]
fn a_relay_is_read_only_as_strict_toml_of_current_schema() {
    let repeated = HELLO.replace("rev = 1", "rev = 1\nrev = 2");
    assert_eq!(code(Relay::parse(&repeated)), "invalid_definition_source");
    let typo = HELLO.replace("effort = \"medium\"", "efort = \"medium\"");
    assert_eq!(code(Relay::parse(&typo)), "invalid_definition_source");
    let legacy_brief = HELLO.replace("goal = \"Return a short result using the supplied output contract.\"", "goal = \"Return a short result using the supplied output contract.\"\nbead_id = \"example-1\"");
    assert_eq!(
        code(Relay::parse(&legacy_brief)),
        "invalid_definition_source"
    );
    let tool = format!("{HELLO}\n[[tool]]\nid = \"tool_json\"\n");
    assert_eq!(code(Relay::parse(&tool)), "invalid_definition_source");
    let wrong_type = HELLO.replace("rev = 1", "rev = \"1\"");
    assert_eq!(code(Relay::parse(&wrong_type)), "invalid_definition_source");
    assert_eq!(
        code(Relay::parse(&HELLO.replace("schema = 9", "schema = 99"))),
        "unsupported_schema"
    );
    assert_eq!(
        code(Relay::parse(&HELLO.replace("schema = 9\n", ""))),
        "unsupported_schema"
    );
}

/// The app's lists draw a board placed by hand where its cards stand; a
/// layout that cannot be read takes only that away.
#[test]
fn a_listed_board_has_the_places_its_user_gave() {
    use ahjo_relay_model::LAYOUT_SCHEMA;
    let scratch = Scratch::new("places");
    scratch.write("relays/hello.relay.toml", HELLO);
    let store = scratch.store();
    let shape = || store.list_boards().unwrap()[0].shape.clone().unwrap();
    assert!(shape().positions.is_empty(), "no layout");
    let relay = store.relay_edit("hello").unwrap().relay;
    let id = &relay.steps[0].id;
    let layout = |by_hand: bool| {
        format!(
            "schema = {LAYOUT_SCHEMA}\nrelay_id = \"{}\"\nrelay_rev = 1\nby_hand = {by_hand}\n\n[[card]]\nid = \"{id}\"\nx = 40\ny = -70\n",
            relay.id
        )
    };
    scratch.write("layout/hello.layout.toml", &layout(false));
    assert!(shape().positions.is_empty(), "arranged by Ahjo");
    scratch.write("layout/hello.layout.toml", &layout(true));
    let placed: Vec<_> = shape().positions.into_iter().flatten().collect();
    assert_eq!(placed, [(40, -70)]);
    let plain = store.list_relays().unwrap()[0].shape.clone().unwrap();
    assert!(
        plain.positions.is_empty(),
        "only the app's lists read layouts"
    );
    scratch.write("layout/hello.layout.toml", "not a layout");
    assert!(shape().positions.is_empty());
}

#[test]
fn one_unreadable_relay_never_hides_the_rest() {
    let scratch = Scratch::new("broken");
    scratch.write("relays/hello.relay.toml", HELLO);
    scratch.write("relays/bad.relay.toml", "schema = 9\nschema = 9\n");
    scratch.write("relays/README.md", "not a relay");
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        "/nonexistent/ahjo-64/moved.relay.toml",
        scratch.0.join("relays/moved.relay.toml"),
    )
    .unwrap();
    let store = scratch.store();
    let listings = store.list_relays().unwrap();
    let slugs: Vec<_> = listings
        .iter()
        .map(|listing| listing.slug.as_str())
        .collect();
    #[cfg(unix)]
    assert_eq!(slugs, ["bad", "hello", "moved"]);
    #[cfg(not(unix))]
    assert_eq!(slugs, ["bad", "hello"]);
    assert!(
        listings[0]
            .broken
            .as_deref()
            .unwrap()
            .starts_with("invalid_definition_source")
    );
    assert_eq!(
        (listings[1].id.as_str(), listings[1].broken.as_deref()),
        ("msn_hello", None)
    );
    #[cfg(unix)]
    {
        let words = format!(
            "{} is a symlink to /nonexistent/ahjo-64/moved.relay.toml, which does not exist",
            scratch.0.join("relays/moved.relay.toml").display()
        );
        assert_eq!(listings[2].broken.as_deref(), Some(words.as_str()));
        let err = store.read_relay("moved").unwrap_err();
        assert_eq!((err.code.as_str(), err.message), ("broken_link", words));
    }
}

#[test]
fn a_symlinked_relay_is_read_through_its_link() {
    let scratch = Scratch::new("linked");
    scratch.write("hello.toml", HELLO);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            scratch.0.join("hello.toml"),
            scratch.0.join("relays/hello.relay.toml"),
        )
        .unwrap();
        assert_eq!(scratch.store().read_relay("hello").unwrap().id, "msn_hello");
    }
}

#[test]
fn a_selector_is_a_slug_or_an_id() {
    let scratch = Scratch::new("selector");
    scratch.write("relays/hello.relay.toml", HELLO);
    scratch.write(
        "relays/copy.relay.toml",
        &HELLO.replace("slug = \"hello\"", "slug = \"copy\""),
    );
    let store = scratch.store();
    assert_eq!(store.resolve("hello").unwrap(), "hello");
    assert_eq!(
        store.resolve("msn_hello").unwrap_err().code,
        "ambiguous_selector"
    );
    assert_eq!(store.resolve("nope").unwrap_err().code, "not_found");
    assert_eq!(store.resolve("../hello").unwrap_err().code, "invalid_name");
}

#[test]
fn comments_and_layout_belong_to_their_relay() {
    let scratch = Scratch::new("comments");
    scratch.write("relays/hello.relay.toml", HELLO);
    let store = scratch.store();
    assert!(store.read_comments("hello").unwrap().comments.is_empty());
    assert_eq!(store.read_layout("hello").unwrap(), None);
    let comments = "schema = 5\nrelay_id = \"msn_hello\"\nrev = 1\nupdated_at = \"2026-11-05T00:00:00Z\"\n\n[[comment]]\nid = \"cmt_1\"\nkind = \"change\"\non = \"relay\"\n\n[[comment.reply]]\nid = \"rpl_1\"\nauthor = \"human:ui\"\ncreated_at = \"2026-11-05T00:00:00Z\"\ntext = \"Keep it short.\"\n";
    scratch.write("comments/hello.comments.toml", comments);
    assert_eq!(store.read_comments("hello").unwrap().on("relay").count(), 1);
    scratch.write(
        "comments/hello.comments.toml",
        &comments.replace("msn_hello", "msn_other"),
    );
    assert!(store.read_comments("hello").unwrap().comments.is_empty());
    scratch.write("layout/hello.layout.toml", "schema = 4\nrelay_id = \"msn_hello\"\nrelay_rev = 1\n[[card]]\nid = \"fmn_work\"\nx = 10\ny = 20\n");
    assert_eq!(store.read_layout("hello").unwrap().unwrap().cards[0].x, 10);
}

#[test]
fn archons_delivery_comments_load() {
    let parity = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/parity");
    let comments = Store::new(parity).read_comments("delivery").unwrap();
    assert_eq!(comments.comments.len(), 8);
    assert_eq!(comments.on("fmn_beads").count(), 1);
}
