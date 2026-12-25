//! The hello: the first frame on every `/ws` connection, saying which node
//! answered and which protocol it speaks. Nodes send it and apps read it;
//! there is no cross-version compatibility, so a client that speaks another
//! protocol stops here.

use serde::Deserialize;

use crate::frame::HELLO;
use crate::json::push_string;

/// The protocol version. Bump it with any change to the `/ws` frames.
/// `bin/ahjo/tests/frames.rs` holds every frame kind's sample, encoded by
/// its real encoder, against `bin/ahjo/tests/frames.txt`, taken at this
/// version: a frame that changes while it stays fails there. After the bump,
/// regenerate with `AHJO_BLESS_FRAMES=1 cargo nextest run -p ahjo --test frames`.
/// At an unchanged version that refuses any sample whose bytes differ or
/// that is new; for a sample added or changed with the wire as it was, add
/// `AHJO_BLESS_SAMPLES=1`.
pub const PROTOCOL: u32 = 28;

/// A node's hello, as it sends it and an app reads it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Hello {
    pub node: String,
    pub device: String,
    pub environment: String,
    pub version: String,
    pub protocol: u32,
    /// The areas it has turned off.
    #[serde(default)]
    pub off: Vec<String>,
}

impl Hello {
    /// `0x00` and JSON: `{"node":…,"device":…,"environment":"wsl","version":"0.0.1","protocol":19}`,
    /// with `"off"` only when some are off, so an older reader sees all on.
    pub fn encode(&self) -> Vec<u8> {
        let mut json = String::from("{\"node\":");
        push_string(&mut json, &self.node);
        json.push_str(",\"device\":");
        push_string(&mut json, &self.device);
        json.push_str(",\"environment\":");
        push_string(&mut json, &self.environment);
        json.push_str(",\"version\":");
        push_string(&mut json, &self.version);
        json.push_str(&format!(",\"protocol\":{}", self.protocol));
        if !self.off.is_empty() {
            json.push_str(&format!(",\"off\":{}", serde_json::json!(self.off)));
        }
        json.push('}');
        let mut frame = vec![HELLO];
        frame.extend_from_slice(json.as_bytes());
        frame
    }

    /// Reads a hello frame, or `None` when the frame is not one or does not read.
    pub fn decode(frame: &[u8]) -> Option<Hello> {
        let (&HELLO, json) = frame.split_first()? else {
            return None;
        };
        serde_json::from_slice(json).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_hello_and_nothing_else() {
        let mut f = vec![HELLO];
        f.extend_from_slice(
            br#"{"node":"n","device":"rig","environment":"wsl","version":"1","protocol":18,"off":["dark"]}"#,
        );
        let h = Hello::decode(&f).unwrap();
        assert_eq!(
            (h.device.as_str(), h.off.as_slice()),
            ("rig", &["dark".to_string()][..])
        );
        assert_eq!(Hello::decode(b"\x01{}"), None);
        assert_eq!(Hello::decode(&[]), None);
    }
}
