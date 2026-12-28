//! A made-up product, Ahjo Lamps, used from another machine than its
//! server's: a scratch account whose only file names the home. The machines
//! update at different moments, so its releases meet each other here.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use ahjo_node_kit::product::{Instance, OLDER_SERVER, Place, Server, serve};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::lamps::{instance, lamps, ran};
use crate::product::{self, LIT, LightLamp, SetLamp, release};

/// The home: its data outlives the servers it runs one after another.
struct Home {
    dir: tempfile::TempDir,
    hall: Instance,
}

impl Home {
    fn new() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let hall = instance(dir.path(), "hall", "");
        Home { dir, hall }
    }

    /// Release `number`'s server, at `address` or a free one.
    async fn serve(&self, number: usize, address: Option<SocketAddr>) -> Server {
        let (product, areas) = release(number);
        let mut hall = self.hall.clone();
        hall.product = product;
        if let (Place::Here(here), Some(address)) = (&mut hall.place, address) {
            here.listen = address;
        }
        serve(&hall, areas).await.unwrap()
    }

    /// The lamps lit so far.
    fn lit(&self) -> Vec<String> {
        let lit = std::fs::read_to_string(self.dir.path().join("hall").join(LIT));
        lit.unwrap_or_default().lines().map(str::to_owned).collect()
    }
}

/// Another machine, whose only file names the home.
struct Device {
    dir: tempfile::TempDir,
    file: PathBuf,
}

impl Device {
    fn of(home: &str) -> Device {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hall.toml");
        std::fs::write(&file, format!("[server]\nhome = \"{home}\"\n")).unwrap();
        Device { dir, file }
    }

    /// What `lamps` of release `number` prints there.
    async fn lamps(&self, number: usize, args: &[&str]) -> (String, String, i32) {
        let mut command = lamps(self.dir.path(), args);
        command
            .env("AHJO_LAMPS", &self.file)
            .env("LAMPS_RELEASE", number.to_string());
        tokio::task::spawn_blocking(move || ran(command))
            .await
            .unwrap()
    }

    fn instance(&self, number: usize) -> Instance {
        Instance::load(release(number).0, &self.file).unwrap()
    }
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).unwrap();
    entries.map(|entry| entry.unwrap().path()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_does_the_same_from_another_machine_and_keeps_nothing_there() {
    let home = Home::new();
    let server = home.serve(1, None).await;
    let address = server.address;
    let device = Device::of(&address.to_string());
    let lit = ("desk lit in hall\n".to_owned(), String::new(), 0);
    assert_eq!(device.lamps(1, &["light", "desk"]).await, lit);
    let refused = "lamps: no lamp is called broken (not_found)\n";
    let broken = device.lamps(1, &["light", "broken"]).await;
    assert_eq!(broken, (String::new(), refused.into(), 1));
    let (_, said, code) = device.lamps(1, &["serve"]).await;
    let runs = "lamps: Ahjo Lamps \"hall\" runs on 127.0.0.1; this machine only connects to it";
    assert!(said.starts_with(runs), "{said}");
    assert_eq!(code, 1);

    server.stop().await.unwrap();
    let (out, said, code) = device.lamps(1, &["light", "late"]).await;
    let silent = format!("lamps: Ahjo Lamps \"hall\" does not answer at {address}: ");
    assert!(said.starts_with(&silent), "{said}");
    assert_eq!((out.as_str(), said.lines().count(), code), ("", 1, 1));
    let server = home.serve(1, Some(address)).await;
    assert_eq!(device.lamps(1, &["light", "desk"]).await, lit);
    assert_eq!(home.lit(), ["desk", "desk"]);
    assert_eq!(files(device.dir.path()), std::slice::from_ref(&device.file));
    server.stop().await.unwrap();
}

/// A server that answers its first `answers` requests as release 1 says what
/// it is, and then says nothing, as one that hangs or is switched off.
async fn hangs_after(answers: usize) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut read = [0; 4096];
        for _ in 0..answers {
            let _ = stream.read(&mut read).await.unwrap();
            let body = r#"{"product": "lamps", "instance": "hall", "version": "1.0.0", "serves": "1.0.0"}"#;
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            stream.write_all((head + body).as_bytes()).await.unwrap();
        }
        while stream.read(&mut read).await.is_ok_and(|read| read > 0) {}
    });
    address
}

/// The limit is the words'; that it ends at all shows the limit is kept.
#[tokio::test(flavor = "multi_thread")]
async fn a_home_that_hangs_is_given_up_on_within_five_seconds() {
    let (silent, stuck) = (hangs_after(0).await, hangs_after(1).await);
    let silent = Device::of(&silent.to_string());
    let stuck = Device::of(&stuck.to_string());
    let light = &["light", "desk"];
    let (silent, stuck) = tokio::join!(silent.lamps(1, light), stuck.lamps(1, light));
    assert!(
        silent.1.contains("nothing within 4 s (no_server)"),
        "{silent:?}"
    );
    let unsure = "did not answer within 5 s; it may still do lamp_light (timeout)";
    assert!(stuck.1.contains(unsure), "{stuck:?}");
    for (_, said, code) in [silent, stuck] {
        assert_eq!((said.lines().count(), code), (1, 1));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn releases_too_far_apart_refuse_before_any_write() {
    for (at_home, here) in [(1, 1), (2, 1), (2, 2), (2, 3), (3, 2), (3, 3)] {
        let home = Home::new();
        let server = home.serve(at_home, None).await;
        let device = Device::of(&server.address.to_string());
        let lit = device.lamps(here, &["light", "desk"]).await;
        let expected = ("desk lit in hall\n".into(), String::new(), 0);
        assert_eq!(lit, expected, "release {here} to {at_home}");
        assert_eq!(home.lit(), ["desk"], "release {here} to {at_home}");
        server.stop().await.unwrap();
    }
    for (at_home, here, said) in [
        (
            1,
            3,
            "runs 1.0.0, too far from this command's 1.2.0; run ahjo upgrade on 127.0.0.1",
        ),
        (
            3,
            1,
            "runs 1.2.0, too far from this command's 1.0.0; run ahjo upgrade on this machine",
        ),
    ] {
        let home = Home::new();
        let server = home.serve(at_home, None).await;
        let device = Device::of(&server.address.to_string());
        let refused = device.lamps(here, &["light", "desk"]).await;
        let said = format!("lamps: Ahjo Lamps \"hall\" {said} (too_far_apart)\n");
        assert_eq!(refused, (String::new(), said, 1));
        assert!(home.lit().is_empty());
        server.stop().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_home_does_not_have_yet_is_said_and_the_rest_works() {
    let home = Home::new();
    let server = home.serve(1, None).await;
    let device = Device::of(&server.address.to_string());
    let expected = "lamps: Ahjo Lamps \"hall\" runs 1.0.0 and does not have lamp_set yet; \
                    run ahjo upgrade on 127.0.0.1 (older_server)\n";
    for verb in ["dim", "light"] {
        let (out, said, code) = device.lamps(2, &[verb, "desk"]).await;
        assert_eq!((out.as_str(), said.as_str(), code), ("", expected, 1));
    }
    let lamp = "desk".into();
    let lit = device.instance(2).call(&LightLamp { lamp }).await;
    assert_eq!(lit.unwrap().lamp, "desk");

    /// `lamp_light` with a field the first release does not know.
    #[derive(Serialize, serde::Deserialize)]
    struct LightWarmly {
        lamp: String,
        kelvin: u16,
    }
    impl ahjo_core::TypedCommand for LightWarmly {
        const NAME: &'static str = "lamp_light";
        type Output = product::LampLit;
    }
    let (lamp, kelvin) = ("warm".into(), 2700);
    let refused = device.instance(2).call(&LightWarmly { lamp, kelvin }).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.code, OLDER_SERVER);
    assert!(refused.message.contains("kelvin"), "{refused}");
    assert_eq!(home.lit(), ["desk"]);

    // A refusal from the command itself, after it wrote, is never taken for
    // one that did nothing, whatever its words.
    let lamp = "cracked".into();
    let refused = device.instance(2).call(&LightLamp { lamp }).await;
    assert_eq!(refused.unwrap_err().code, "invalid_argument");
    assert_eq!(home.lit(), ["desk", "cracked"]);
    server.stop().await.unwrap();
}

/// A field inside another is not dropped unsaid either.
#[tokio::test(flavor = "multi_thread")]
async fn a_nested_field_the_home_does_not_know_is_refused_before_the_write() {
    #[derive(Serialize, serde::Deserialize)]
    struct Shade {
        colour: String,
        fringe: bool,
    }
    #[derive(Serialize, serde::Deserialize)]
    struct SetFringed {
        lamp: String,
        percent: u8,
        shade: Shade,
    }
    impl ahjo_core::TypedCommand for SetFringed {
        const NAME: &'static str = "lamp_set";
        type Output = product::LampLit;
    }
    let home = Home::new();
    let server = home.serve(2, None).await;
    let device = Device::of(&server.address.to_string());
    let shade = Shade {
        colour: "red".into(),
        fringe: true,
    };
    let set = SetFringed {
        lamp: "desk".into(),
        percent: 50,
        shade,
    };
    let refused = device.instance(3).call(&set).await.unwrap_err();
    assert_eq!(refused.code, OLDER_SERVER);
    assert!(refused.message.contains("shade.fringe"), "{refused}");
    assert!(home.lit().is_empty());
    server.stop().await.unwrap();
}

/// An app or a long `wait` goes on while the home is updated under it.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_replaced_by_one_too_far_on_is_asked_again() {
    let home = Home::new();
    let server = home.serve(1, None).await;
    let address = server.address;
    let first = Device::of(&address.to_string()).instance(1);
    let light = || LightLamp {
        lamp: "desk".into(),
    };
    first.call(&light()).await.unwrap();
    server.stop().await.unwrap();
    let server = home.serve(2, Some(address)).await;
    first.call(&light()).await.unwrap();
    server.stop().await.unwrap();
    let server = home.serve(3, Some(address)).await;
    assert_eq!(
        first.call(&light()).await.unwrap_err().code,
        "too_far_apart"
    );
    let set = SetLamp {
        lamp: "desk".into(),
        percent: 100,
        shade: None,
    };
    let set = first.call(&set).await;
    assert_eq!(set.unwrap_err().code, "too_far_apart");
    assert_eq!(home.lit(), ["desk", "desk"]);
    server.stop().await.unwrap();
}
