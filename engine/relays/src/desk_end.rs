//! A path that ends on Desk: the step before its End posts the ask, and the
//! line `desk ask` prints once it has, `<ID> <address>#<ID>`, is what says
//! so. Ahjo posts nothing and reads nothing from the desk; the line is the
//! step's word, and it is what the run links to.
use crate::{RunEvent, run_replay::Replay};
use ahjo_relay_model::{DeskAsk, EndOutcome, Relay};

/// How much of what a step said instead of a posted ask the run tells.
const SAID: usize = 600;

/// What reached a relay's Desk ends.
#[derive(Default)]
pub(crate) struct DeskEnds {
    pub asks: Vec<DeskAsk>,
    /// The first End reached without a posted ask, and why the run failed.
    pub unposted: Option<(String, String)>,
}

pub(crate) fn read(relay: &Relay, events: &[RunEvent]) -> DeskEnds {
    let mut ends = DeskEnds::default();
    if !relay.ends.iter().any(|end| end.outcome == EndOutcome::Desk) {
        return ends;
    }
    for delivery in Replay::read(relay, events).ended {
        if delivery.outcome != EndOutcome::Desk {
            continue;
        }
        match posted(&delivery.findings) {
            Some((id, url)) => {
                if !ends.asks.iter().any(|ask| ask.url == url) {
                    ends.asks.push(DeskAsk {
                        id,
                        url,
                        card_id: delivery.end_id,
                    });
                }
            }
            None if ends.unposted.is_none() => {
                let why = unposted(&delivery.findings);
                ends.unposted = Some((delivery.end_id, why));
            }
            None => {}
        }
    }
    ends
}

/// The last ask `text` says was posted: a line of its own holding the ask's
/// id and its address, which ends in the same id.
fn posted(text: &str) -> Option<(String, String)> {
    text.lines().rev().find_map(|line| {
        let (id, url) = line.trim().split_once(' ')?;
        let (page, fragment) = url.split_once('#')?;
        let letters = id.trim_end_matches(|c: char| c.is_ascii_digit());
        let is_id = !letters.is_empty()
            && letters.len() < id.len()
            && letters.chars().all(|c| c.is_ascii_uppercase());
        let rest = page
            .strip_prefix("https://")
            .or_else(|| page.strip_prefix("http://"))?;
        let place = rest.split(['/', '?']).next().unwrap_or_default();
        let is_plain = url.chars().all(|c| c.is_ascii_graphic() && c != '\\') && is_place(place);
        (is_id && fragment == id && is_plain).then(|| (id.to_owned(), url.to_owned()))
    })
}

/// Whether `place` is a host with or without a port. A user in it is refused:
/// such an address can read as one host and open another.
fn is_place(place: &str) -> bool {
    let (is_host, port) = match place.strip_prefix('[') {
        Some(rest) => {
            let Some((address, port)) = rest.split_once(']') else {
                return false;
            };
            (address.parse::<std::net::Ipv6Addr>().is_ok(), port)
        }
        None => {
            let (host, port) = place.split_at(place.find(':').unwrap_or(place.len()));
            let is_name = host.split('.').all(|label| {
                !label.is_empty()
                    && label
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            });
            (is_name, port)
        }
    };
    let is_port = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|port| port.parse::<u16>().is_ok());
    is_host && is_port
}

fn unposted(said: &str) -> String {
    let said = said.trim();
    if said.is_empty() {
        return "The step before this end gave no posted Desk ask, and said nothing. Look on the desk before posting again.".into();
    }
    // What went wrong is at the end of what a command prints.
    let cut = said.chars().count().saturating_sub(SAID);
    let tail: String = said.chars().skip(cut).collect();
    let more = if cut > 0 { "…" } else { "" };
    format!(
        "The step before this end gave no posted Desk ask. Look on the desk before posting again. It said: {more}{tail}"
    )
}

#[cfg(test)]
mod tests {
    use super::posted;

    #[test]
    fn only_the_line_desk_prints_for_a_posted_ask_counts() {
        let url = "http://rig.example:18782/#AH7";
        let ask = Some(("AH7".to_owned(), url.to_owned()));
        assert_eq!(posted(&format!("AH7 {url}")), ask);
        assert_eq!(
            posted(&format!(
                "checking\nAH7 {url}\nTied to tmux session lead\nexit code: 0"
            )),
            ask
        );
        assert_eq!(
            posted(&format!("AH6 http://rig.example/#AH6\nAH7 {url}")),
            ask,
            "the last one posted"
        );
        for plain in [
            "http://[::1]:18782/#AH7",
            "https://rig.example/desk?a=1#AH7",
        ] {
            assert_eq!(
                posted(&format!("AH7 {plain}")),
                Some(("AH7".to_owned(), plain.to_owned()))
            );
        }
        for not in [
            "",
            "AH7\nPOSTED",
            "NOT POSTED\nexit code: 1",
            "AH7 in /scratch/desk (scratch store; set DESK_URL to print its address)",
            "AH7 http://rig.example/#AH8",
            "AH7 http://rig.example/",
            "ah7 http://rig.example/#ah7",
            "AH7 file:///etc/passwd#AH7",
            "AH7 javascript:alert(1)#AH7",
            "AH7 http://#AH7",
            "AH7 http://rig.example:bad/#AH7",
            "AH7 http://[invalid]/#AH7",
            "AH7 http://[::1/#AH7",
            "AH7 http://rig..example/#AH7",
            "AH7 http://%zz/#AH7",
            "AH7 http://rig.example@evil.example/#AH7",
            "AH7 http://rig.example/a b#AH7",
            "see AH7 http://rig.example/#AH7",
        ] {
            assert_eq!(posted(not), None, "{not:?}");
        }
    }
}
