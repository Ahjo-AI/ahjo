//! How a test run on this machine proves to the connectors' door that it is
//! one (SECURITY.md, A new client is told): it shows the secret in [`PROOF`]
//! in the header [`HEADER`]. The address a call comes from proves nothing,
//! as every chat's calls reach the door through a tunnel that ends here.
//!
//! `skills/change-ahjo/connector-test` makes the file and shows it. The node
//! only reads it, anew for each message that shows something, so that a new
//! or deleted file counts at once.

use std::path::Path;

use axum::http::HeaderMap;
use sha2::{Digest, Sha256};

/// The secret, in the node's dir: 32 random bytes as 64 hex digits. Files
/// withholds it from chats, also while it is not there yet.
pub const PROOF: &str = "connector-test-proof";

const HEADER: &str = "x-ahjo-test";
const DIGITS: usize = 64;

/// What Cloudflare adds to every request it brings from the internet, and no
/// caller can leave out: a call with one is not from this machine, even with
/// a proof that leaked.
const FROM_THE_INTERNET: &[&str] = &["cf-connecting-ip", "cf-ray"];

/// Whether the message with `headers` is a test's, by the secret kept in
/// `dir`. What it shows is taken out of `headers`, right or wrong, so that
/// nothing after this can log it, record it or answer with it.
pub(super) fn take(headers: &mut HeaderMap, dir: &Path) -> bool {
    let Some(shown) = headers.remove(HEADER) else {
        return false;
    };
    if FROM_THE_INTERNET.iter().any(|h| headers.contains_key(*h)) {
        return false;
    }
    let file = dir.join(PROOF);
    if !file.exists() {
        return false;
    }
    let kept = match crate::config::private_text(&file) {
        Ok(kept) => kept,
        Err(why) => {
            // It names the file and what is wrong, never what is in it.
            eprintln!("ahjo: no call counts as a test of the connectors: {why}");
            return false;
        }
    };
    let kept = kept.trim_end();
    // An empty or cut file is no secret.
    let is_secret = kept.len() == DIGITS && kept.bytes().all(|b| b.is_ascii_hexdigit());
    // By their hashes, so that the time it takes says nothing of the secret.
    is_secret && Sha256::digest(kept) == Sha256::digest(shown.as_bytes())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const SECRET: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    fn shows(dir: &Path, headers: &[(&'static str, &str)]) -> bool {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.append(*name, value.parse().unwrap());
        }
        let is_test = take(&mut map, dir);
        assert!(!map.contains_key(HEADER), "what was shown goes no further");
        is_test
    }

    fn keep(dir: &Path, text: &str, mode: u32) {
        let file = dir.join(PROOF);
        std::fs::write(&file, text).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn only_the_whole_secret_from_a_private_file_proves_a_test() {
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path();
        assert!(!shows(dir, &[(HEADER, SECRET)]), "no file is kept");

        keep(dir, &format!("{SECRET}\n"), 0o600);
        assert!(shows(dir, &[(HEADER, SECRET)]));
        assert!(!shows(dir, &[]));
        for wrong in ["", "yes", &SECRET[1..], &SECRET.replace('0', "1")] {
            assert!(!shows(dir, &[(HEADER, wrong)]), "{wrong:?}");
        }
        assert!(!shows(dir, &[(HEADER, "yes"), (HEADER, SECRET)]));

        for (text, mode) in [
            ("", 0o600),
            (&SECRET[..40], 0o600),
            (SECRET, 0o640),
            (SECRET, 0o604),
        ] {
            keep(dir, text, mode);
            assert!(!shows(dir, &[(HEADER, text)]), "{text:?} {mode:o}");
        }
    }

    #[test]
    fn a_call_from_the_internet_is_no_test_though_it_shows_the_secret() {
        let scratch = tempfile::tempdir().unwrap();
        keep(scratch.path(), SECRET, 0o600);
        for (name, value) in [("cf-connecting-ip", "203.0.113.7"), ("cf-ray", "8f-HEL")] {
            assert!(!shows(scratch.path(), &[(HEADER, SECRET), (name, value)]));
        }
        assert!(shows(scratch.path(), &[(HEADER, SECRET)]));
    }
}
