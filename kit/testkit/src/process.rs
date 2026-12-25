//! `ahjo serve` processes a test started, trusted only once they say they
//! serve where the test asked.

use std::io::{BufRead, BufReader};
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

/// An `ahjo serve` this test started, killed when dropped.
pub struct Node {
    pub child: Child,
    /// Where the node said it serves.
    pub address: SocketAddr,
    /// Where it says its connectors' door serves ([`Node::door`]).
    door: mpsc::Receiver<SocketAddr>,
    /// Its home, a folder of the test's own.
    home: std::path::PathBuf,
}

impl Node {
    /// The folder it keeps its settings and what it makes in.
    pub fn dir(&self) -> std::path::PathBuf {
        self.home.join(".config/ahjo")
    }

    /// Starts `command`, an `ahjo serve` without `--listen`, on `listen`, and
    /// returns once the node reports serving there. Port 0 takes the port the
    /// node binds, so no port is picked and released before it binds. A node
    /// that exits first, as one that cannot bind does, fails the test rather
    /// than leaving it to reach whatever answers on that port. Its home and
    /// XDG folders are of the test's own, gone when it drops.
    pub fn start(command: &mut Command, listen: SocketAddr) -> Node {
        let home = crate::fresh_dir("ahjo-serve-home");
        for (name, dir) in [
            ("XDG_CONFIG_HOME", ".config"),
            ("XDG_DATA_HOME", ".local/share"),
            ("XDG_STATE_HOME", ".local/state"),
            ("XDG_CACHE_HOME", ".cache"),
        ] {
            command.env(name, home.join(dir));
        }
        let mut child = command
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .arg("--listen")
            .arg(listen.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start ahjo serve");
        let stderr = child.stderr.take().unwrap();
        let (served, serving) = mpsc::channel();
        let (opened, door) = mpsc::channel();
        // Its diagnostics stay in the test's output, and reading on keeps the
        // pipe from filling.
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                eprintln!("{line}");
                if let Some(address) = serving_on(&line) {
                    let _ = served.send(address);
                }
                if let Some(address) = door_on(&line) {
                    let _ = opened.send(address);
                }
            }
        });
        let mut node = Node {
            child,
            address: listen,
            door,
            home,
        };
        match serving.recv_timeout(crate::timeout(Duration::from_secs(30))) {
            Ok(address) => {
                assert!(
                    address.ip() == listen.ip()
                        && (listen.port() == 0 || address.port() == listen.port()),
                    "ahjo serve asked for {listen} serves on {address}"
                );
                node.address = address;
                node
            }
            Err(RecvTimeoutError::Disconnected) => panic!(
                "ahjo serve on {listen} exited before serving: {:?}",
                node.child.wait()
            ),
            Err(RecvTimeoutError::Timeout) => {
                panic!("ahjo serve on {listen} did not serve within 30 s")
            }
        }
    }

    /// The connectors' door, on the port it bound, of a node whose config
    /// gives it `[node] connectors` with port 0. Asked once.
    pub fn door(&self) -> SocketAddr {
        self.door
            .recv_timeout(crate::timeout(Duration::from_secs(30)))
            .expect("the node says where its connectors' door serves")
    }

    /// The node's home, gone when it drops.
    pub fn home(&self) -> &std::path::Path {
        &self.home
    }

    /// Kills the node and waits until it has exited.
    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// The address in the line that says where the connectors' door serves.
fn door_on(line: &str) -> Option<SocketAddr> {
    line.strip_prefix("ahjo: connectors' door serving the tool sets on http://")?
        .parse()
        .ok()
}

/// The address in `ahjo: node ID (DEVICE, ENVIRONMENT) serving http://ADDRESS`.
fn serving_on(line: &str) -> Option<SocketAddr> {
    line.strip_prefix("ahjo: node ")?
        .rsplit_once(" serving http://")?
        .1
        .parse()
        .ok()
}
