//! The hello this node sends first on every `/ws` connection
//! ([`ahjo_core::Hello`] writes and reads it).

use crate::closed::{self, Closed};
use crate::identity::Identity;
use ahjo_core::{Hello, PROTOCOL};

/// The hello this node sends, saying which of its areas are `off` and which it
/// `closed`.
pub(crate) fn hello(node: &Identity, off: &[&str], closed: &[Closed]) -> Vec<u8> {
    Hello {
        node: node.id.as_str().into(),
        device: node.device.clone(),
        environment: node.environment.name().into(),
        version: crate::VERSION.into(),
        protocol: PROTOCOL,
        off: off.iter().map(|area| area.to_string()).collect(),
        closed: closed::said(closed),
    }
    .encode()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::Environment;

    #[test]
    fn reads_back_the_hello_it_sends() {
        let node = Identity {
            id: "0123abcd".into(),
            device: "rig".into(),
            environment: Environment::Windows,
        };
        let hello = Hello::decode(&hello(&node, &["lights"], &[])).unwrap();
        assert_eq!(hello.node, "0123abcd");
        assert_eq!(hello.device, "rig");
        assert_eq!(hello.environment, "windows");
        assert_eq!(hello.protocol, PROTOCOL);
        assert_eq!(hello.off, ["lights"]);
        assert_eq!(Hello::decode(b"\x01{}"), None);
        assert_eq!(Hello::decode(b""), None);
    }

    #[test]
    fn says_who_answered_and_which_protocol() {
        let node = Identity {
            id: "0123abcd".into(),
            device: "rig \"main\"".into(),
            environment: Environment::Wsl,
        };
        let frame = hello(&node, &[], &[]);
        assert_eq!(frame[0], 0x00);
        assert_eq!(
            std::str::from_utf8(&frame[1..]).unwrap(),
            format!(
                r#"{{"node":"0123abcd","device":"rig \"main\"","environment":"wsl","version":"{}","protocol":{}}}"#,
                crate::VERSION,
                ahjo_core::PROTOCOL
            )
        );
    }
}
