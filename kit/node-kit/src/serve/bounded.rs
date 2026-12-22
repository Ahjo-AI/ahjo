//! Serving an address that something outside this machine reaches: so many
//! connections at once, and none kept for one that says nothing.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Extension;
use axum::Router;
use axum::extract::ConnectInfo;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, oneshot};

use super::Serving;

/// How long to wait when no connection can be taken, as when this process
/// has no file left to open.
const REST: Duration = Duration::from_millis(200);

impl Serving {
    /// As [`Serving::start`], with at most `most` connections at a time; the
    /// next waits. One whose request's head does not come `within` is closed.
    pub(crate) fn bounded(
        listener: TcpListener,
        routes: Router,
        most: usize,
        within: Duration,
    ) -> Serving {
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let ending = GracefulShutdown::new();
            tokio::select! {
                _ = stopped => {}
                () = take(&listener, &routes, most, within, &ending) => {}
            }
            // Nothing new is taken while those under way end.
            drop(listener);
            ending.shutdown().await;
            Ok(())
        });
        Serving { stop, task }
    }
}

async fn take(
    listener: &TcpListener,
    routes: &Router,
    most: usize,
    within: Duration,
    ending: &GracefulShutdown,
) {
    let turns = Arc::new(Semaphore::new(most));
    loop {
        let Ok(turn) = turns.clone().acquire_owned().await else {
            return;
        };
        let (stream, peer) = match listener.accept().await {
            Ok(taken) => taken,
            Err(_) => {
                tokio::time::sleep(REST).await;
                continue;
            }
        };
        let routes = routes
            .clone()
            .layer(Extension(ConnectInfo::<SocketAddr>(peer)));
        let connection = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(within)
            .serve_connection(TokioIo::new(stream), TowerToHyperService::new(routes));
        let connection = ending.watch(connection);
        tokio::spawn(async move {
            // One that breaks off is its caller's to notice.
            let _ = connection.await;
            drop(turn);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn connections_that_say_nothing_are_closed_and_make_room() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let peer = |ConnectInfo(peer): ConnectInfo<SocketAddr>| async move { peer.to_string() };
        let routes = Router::new().route("/", get(peer));
        let within = Duration::from_millis(200);
        let started = std::time::Instant::now();
        let serving = Serving::bounded(listener, routes, 2, within);
        let mut silent = Vec::new();
        for _ in 0..2 {
            silent.push(TcpStream::connect(at).await.unwrap());
        }
        silent[1].write_all(b"GET / HTTP/1.1\r\nHo").await.unwrap();
        // There is no room for this one until they are closed.
        let mut third = TcpStream::connect(at).await.unwrap();
        let asked = b"GET / HTTP/1.1\r\nHost: here\r\nConnection: close\r\n\r\n";
        third.write_all(asked).await.unwrap();
        let mut said = String::new();
        third.read_to_string(&mut said).await.unwrap();
        assert!(said.starts_with("HTTP/1.1 200"), "{said}");
        assert!(started.elapsed() >= within, "it did not wait for room");
        let own = third.local_addr().unwrap().to_string();
        assert!(said.ends_with(&own), "{said}");
        for mut one in silent {
            let mut rest = Vec::new();
            let _ = one.read_to_end(&mut rest).await;
        }
        serving.stop().await.unwrap();
        assert!(TcpListener::bind(at).await.is_ok(), "the address is free");
    }
}
