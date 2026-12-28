//! When quoted words were said, and whose they are.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use ahjo_brain_engine::{Brain, Places, Said, Whose};

struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Home {
        let home = Home(tempfile::tempdir().unwrap());
        fs::create_dir_all(home.pages()).unwrap();
        home.git(&["init", "-q", "-b", "main"], "2031-02-01");
        home
    }

    fn pages(&self) -> PathBuf {
        self.0.path().join("pages")
    }

    /// Writes the page and commits it on `day`.
    fn write(&self, path: &str, text: &str, day: &str, message: &str) {
        fs::write(self.pages().join(path), text).unwrap();
        self.git(&["add", "-A"], day);
        self.git(&["commit", "-q", "-m", message], day);
    }

    fn git(&self, args: &[&str], day: &str) {
        let time = format!("{day}T12:00:00Z");
        let done = Command::new("git")
            .arg("-C")
            .arg(self.pages())
            .args(["-c", "user.name=Robin"])
            .args(["-c", "user.email=robin@example.invalid"])
            .args(args)
            .env("GIT_AUTHOR_DATE", &time)
            .env("GIT_COMMITTER_DATE", &time)
            .env("GIT_CONFIG_GLOBAL", self.0.path().join("none"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    }

    fn said(&self, page: &str, quote: &str) -> Said {
        let brain = Brain::open(&Places {
            pages: self.pages(),
            sources: self.0.path().join("sources"),
            index: self.0.path().join("index"),
            model: None,
            policy: String::new(),
        })
        .unwrap();
        assert!(brain.quoted(page, quote).unwrap().is_ok(), "{quote}");
        brain
            .said(page, quote, &|name| name == "pine", Some("robin-pc"))
            .unwrap()
    }

    /// Commits `record` as Desk does, a round at a time.
    fn file(&self, page: &str, record: &str) {
        self.file_as(page, record, FIRST, SECOND);
    }

    fn file_as(&self, page: &str, record: &str, one: &str, two: &str) {
        let round = |number: u32| record.find(&format!("\n## Round {number}: ")).unwrap();
        let first = record[..round(2)].to_owned() + &record[round(1)..];
        self.write(&format!("{page}.md"), &first, "2031-02-04", one);
        self.write(&format!("{page}.md"), record, "2031-02-09", two);
    }

    /// Whose the words are, of which agent, and of which day.
    #[track_caller]
    fn is(&self, page: &str, quote: &str, whose: Whose, name: Option<&str>, on: Option<&str>) {
        let said = self.said(page, quote);
        let told = (said.whose, said.name.as_deref(), said.on.as_deref());
        assert_eq!(told, (whose, name, on), "{quote}");
    }
}

const FIRST: &str = "desk: Robin's answers, AB12 round 1";
const SECOND: &str = "desk: Robin's answers, AB12 round 2";

/// As `engine/desk` writes it.
const RECORD: &str = "---\nkind: note\nsummary: \"Harbour desk AB12, round 2: Robin sent back\"\n\
origin: desk\nupdated: 2031-02-09\n---\n\n# AB12: Which wood\n\n\
Robin's answers on the Harbour decision desk, as text: what each round asked and showed, and the \
answer to it.\n\n\
## Round 2: Which wood, then\n\n\
Asked 2031-02-08 by hull-lead (grill); answered 2031-02-09.\n\n\
**Question:** Two matters are open on the hull.\n\n\
### Q1. The planks\n\nShall the planks be of larch this time?\n\n\
**Options:**\n- A. Larch planks throughout: they are cheaper by far\n- B. Oak\n\n\
**Recommended:** Larch, as it does not rot so soon\n\n\
Follows round 1's \"Which wood\", where Robin sent it back with a word.\n\n\
**Robin:** picked B. Oak \u{2014} \"I want it to outlast my children\"\n\n\
### Q2. The mast\n\nShall the mast be made of one spruce?\n\n\
**Robin:** wrote \"ask the sailmaker about it first\"\n\n\
**Robin:** **answered 2 of 2 questions**: \"Mind the budget this winter.\n\nAnd say what the tar costs.\"\n\n\
**Conversation:**\n- hull-lead (hull-3): the tar costs forty a barrel\n\
- Robin: then buy only two barrels of it\n\n\
## Round 1: Which wood\n\n\
Asked 2031-02-03 by an agent (accept); answered 2031-02-04.\n\n\
**Question:** Shall the whole hull be of pine wood?\n\n\
**Robin:** **sent back**: \"Pine rots, think again please.\"\n";

#[test]
fn a_desk_record_tells_the_users_answer_from_what_an_agent_asked() {
    let home = Home::new();
    home.file("ab12", RECORD);
    let user = |quote, on| home.is("ab12", quote, Whose::User, None, on);
    let agent = |quote, name, on| home.is("ab12", quote, Whose::Agent, name, on);
    let unknown = |quote| home.is("ab12", quote, Whose::Unknown, None, None);

    user("I want it to outlast my children", Some("2031-02-09"));
    user("ask the sailmaker about it first", Some("2031-02-09"));
    user("Mind the budget this winter.", Some("2031-02-09"));
    user("And say what the tar costs.", Some("2031-02-09"));
    user("Pine rots, think again please.", Some("2031-02-04"));
    let asked = |quote| agent(quote, Some("hull-lead"), Some("2031-02-08"));
    asked("Two matters are open on the hull.");
    asked("Larch, as it does not rot so soon");
    asked("Shall the mast be made of one spruce?");
    let unnamed = "Shall the whole hull be of pine wood?";
    agent(unnamed, None, Some("2031-02-03"));
    // The desk keeps no day of what is said under a round.
    agent("the tar costs forty a barrel", Some("hull-lead"), None);
    user("then buy only two barrels of it", None);
    // The desk's own words, and words over two of them.
    unknown("where Robin sent it back with a word");
    unknown("what each round asked and showed");
    unknown("made of one spruce? **Robin:** wrote \"ask the sailmaker");
    let since = home
        .said("ab12", "Pine rots, think again please.")
        .on_page_since;
    assert_eq!(since.as_deref(), Some("2031-02-04"));
}

/// What an option is called and what a check said stand in the user's answer,
/// and are not the user's words.
#[test]
fn in_the_users_answer_only_the_users_words_are_the_users() {
    let home = Home::new();
    let user = |page: &str, quote: &str| {
        home.is(page, quote, Whose::User, None, Some("2031-02-04"));
    };
    // They may be the agent's, where it listed the option.
    let not_users = |page: &str, quote: &str| {
        assert_ne!(home.said(page, quote).whose, Whose::User, "{quote}");
    };
    let file_by = |asker: &str, page: &str, options: &str, answer: &str| {
        let text = format!(
            "---\nkind: note\norigin: desk\n---\n\n# AB12: Wood\n\nRobin's answers on the Harbour \
             decision desk, as text: what each round asked.\n\n## Round 1: Wood\n\n\
             Asked 2031-02-03 by {asker} (pick); answered 2031-02-04.\n\n{options}\
             **Robin:** {answer}\n"
        );
        home.write(&format!("{page}.md"), &text, "2031-02-04", FIRST);
    };
    let file = |page: &str, options: &str, answer: &str| {
        file_by("hull-lead", page, options, answer);
    };
    let talk = "\n**Conversation:**\n- hull-lead: we shall \"see\" to it then, and soon\n";

    file(
        "plain",
        "",
        &format!("**sent back**: \"Not \"so\" soon,\nI say\"\n{talk}"),
    );
    user("plain", "**sent back**: \"Not \"so\" soon, I say");
    let agent = "to it then, and soon";
    let day = None;
    home.is("plain", agent, Whose::Agent, Some("hull-lead"), day);

    let options = "**Options:**\n- A. Call it: \"Foo and Bar\" now: it is short\n- B. Oak\n\n";
    let picked = "picked **A. Call it: \"Foo and Bar\" now**";
    file("named", options, &format!("{picked}\n{talk}"));
    not_users("named", "\"Foo and Bar\" now");
    home.is("named", agent, Whose::Agent, Some("hull-lead"), day);
    file(
        "told",
        options,
        &format!("{picked}: \"Short is good enough\"\n{talk}"),
    );
    user("told", "Short is good enough");
    not_users("told", "\"Foo and Bar\" now");

    not_users("told", "picked **A. Call it");

    file(
        "job",
        "",
        "**done, 3 of 3 planks are there**: \"It was heavy work\"\n",
    );
    user("job", "It was heavy work");
    not_users("job", "3 of 3 planks are there");
    not_users("job", "done, 3 of 3 planks are");
    let question = |name: &str, answer: &str| {
        format!("### Q1. Wood\n\n**Options:**\n- {name}\n- B. Oak\n\n**Robin:** {answer}\n\n")
    };
    let all = "**answered 1 of 1 questions**\n";
    let asked = question(
        "A. Pine",
        "picked A. Pine + 1 pin \u{2014} \"for the good smell\"",
    );
    file("one", &asked, all);
    user("one", "for the good smell");
    not_users("one", "picked A. Pine + 1 pin");
    let talk = "**accepted**\n\n**Conversation:**\n- Robin: so be it for now\n";
    // Where the asker has the user's name it is not known who asked.
    file_by("Robin", "talk", "", talk);
    home.is("talk", "so be it for now", Whose::User, None, None);
    let asked = "answered 2031-02-04.\n\nRopes are what we need most.";
    let text = fs::read_to_string(home.pages().join("talk.md")).unwrap();
    let text = text.replace("answered 2031-02-04.", asked);
    home.write("asker.md", &text, "2031-02-04", FIRST);
    home.is(
        "asker",
        "Ropes are what we need most.",
        Whose::Unknown,
        None,
        None,
    );
}

/// The asker of a round is named where the record has a name, a session's or a
/// label's: not the user's, and not the computer's account, which older records
/// have for an agent that gave none (ahjo-uoxx).
#[test]
fn who_asked_is_named_only_where_the_record_has_a_name() {
    let home = Home::new();
    let of = |asker: &str| {
        let text = RECORD.replace("by hull-lead (grill)", &format!("by {asker} (grill)"));
        home.file("ab12", &text);
        let said = home.said("ab12", "Two matters are open on the hull.");
        (said.whose, said.name)
    };
    let agent = |name: Option<&str>| (Whose::Agent, name.map(str::to_owned));
    assert_eq!(of("hull-4"), agent(Some("hull-4")));
    assert_eq!(of("hull-4.1 (Pine)"), agent(Some("hull-4.1")));
    for unnamed in ["robin-pc", "an agent", "agent"] {
        assert_eq!(of(unnamed), agent(None), "{unnamed}");
    }
    assert_eq!(of("Robin"), (Whose::Unknown, None));
}

#[test]
fn a_dated_entry_gives_its_day_and_an_undated_page_none() {
    let home = Home::new();
    let page = "---\nkind: note\nupdated: 2031-02-05\n---\n# The yard\n\n\
        The yard has stood here since the flood.\n\n\
        ## 2031-02-04: the slipway\n\nThe slipway was greased with tallow.\n\n\
        ### What it took\n\nThree people and a whole morning.\n\n\
        ## Log\n\n\
        - 2031-02-03: the crane was mended again\n  and painted green after that\n\
        - **2031-02-02** \u{2014} the gate was hung anew\n\
        - the gate needs oil every other week\n\
        - 2031-02-01 the storm took the roof\n\
        - 2031-01-02: the ice came to the harbour\n\
        - 2031-02-06: the launch of the new boat\n\
        - 2031-02-01 \u{2013} 2031-02-03: the yard stood closed\n\n\
        2031-02-05. The rope came at long last.\n\nIt was the wrong rope once more.\n";
    home.write("yard.md", page, "2031-02-05", "Write it down");
    // Its last change is not the day of what was there before.
    let more = page.replace("updated: 2031-02-05", "updated: 2031-03-01");
    let more = format!("{more}\nThe gulls are back in number.\n");
    home.write("yard.md", &more, "2031-03-01", "More");
    let on = |quote, day| home.is("yard", quote, Whose::Unknown, None, day);
    on("The slipway was greased with tallow.", Some("2031-02-04"));
    on("Three people and a whole morning.", Some("2031-02-04"));
    on(
        "crane was mended again and painted green",
        Some("2031-02-03"),
    );
    on("the gate was hung anew", Some("2031-02-02"));
    on("The rope came at long last.", Some("2031-02-05"));
    for undated in [
        "The yard has stood here since the flood.",
        "the gate needs oil every other week",
        "It was the wrong rope once more.",
        // A day in the text, one long before it was written, one to come,
        // and several.
        "the storm took the roof",
        "the ice came to the harbour",
        "the launch of the new boat",
        "the yard stood closed",
    ] {
        on(undated, None);
        let since = home.said("yard", undated).on_page_since;
        assert_eq!(since.as_deref(), Some("2031-02-05"), "{undated}");
    }
    let last = home.said("yard", "The gulls are back in number.");
    assert_eq!(last.on, None);
    assert_eq!(last.on_page_since.as_deref(), Some("2031-03-01"));

    // The same words under two dates are of neither.
    let twice =
        "# Twice\n\n- 2031-02-03: the pump was run dry\n- 2031-02-04: the pump was run dry\n";
    home.write("twice.md", twice, "2031-02-05", "Twice");
    home.is("twice", "the pump was run dry", Whose::Unknown, None, None);

    fs::write(
        home.pages().join("new.md"),
        "# New\n\nNobody has committed this.\n",
    )
    .unwrap();
    assert_eq!(
        home.said("new", "Nobody has committed this."),
        Said::default()
    );
}

#[test]
fn a_note_is_of_who_wrote_it_where_its_first_commit_says_so() {
    let home = Home::new();
    let handed = |origin: &str| {
        format!(
            "---\nkind: note\n{origin}updated: 2031-02-03\n---\n# Tar\n\nTar keeps well in the \
             cold.\n\nRobin said \"never heat it indoors\".\n\nHanded to the brain on \
             2031-02-03.\n"
        )
    };
    home.write(
        "tar.md",
        &handed("origin: pine\n"),
        "2031-02-03",
        "Inbox: Tar (pine)",
    );
    home.write("pitch.md", &handed(""), "2031-02-03", "Inbox: Tar");
    let more = handed("").replace("# Tar\n", "# Tar\n\nPitch does not keep so well.\n");
    home.write("pitch.md", &more, "2031-02-06", "More of it");
    let agent = |page, name| {
        let quote = "Tar keeps well in the cold.";
        home.is(page, quote, Whose::Agent, name, Some("2031-02-03"));
    };
    agent("tar", Some("pine"));
    agent("pitch", None);
    let more = more.replace("# Tar\n", "# Tar\n\nTurpentine is dearer than pitch.\n");
    home.write("pitch.md", &more, "2031-02-07", "Inbox: Tar");
    let later = "Turpentine is dearer than pitch.";
    home.is("pitch", later, Whose::Unknown, None, None);
    // Somebody else's words in it, and words that came later.
    home.is("tar", "never heat it indoors", Whose::Unknown, None, None);
    home.is(
        "pitch",
        "Pitch does not keep so well.",
        Whose::Unknown,
        None,
        None,
    );

    // Anybody can write a page like those that Ahjo Brain's own app writes.
    let kept = "---\nkind: user-note\norigin: ahjo-brain\nupdated: 2031-02-04\n---\n# Glass\n\n\
        The glass fogs at dawn.\n";
    home.write("glass.md", kept, "2031-02-04", "Keep a note");
    home.is(
        "glass",
        "The glass fogs at dawn.",
        Whose::Unknown,
        None,
        None,
    );
}
