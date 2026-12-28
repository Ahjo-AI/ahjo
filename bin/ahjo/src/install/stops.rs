//! A stop that `ahjo upgrade` hears (SIGTERM, SIGHUP, SIGINT) and answers
//! itself, by putting the old builds back ([`super::upgrade`]).

use ahjo_core::Error;

/// The signals that ask a command to stop, heard rather than left to end
/// it. Once made, this process hears them to its end. One that was ignored
/// when it began stays so: `nohup ahjo upgrade` outlives its terminal.
#[cfg(unix)]
pub(super) struct Stops {
    signals: Vec<(&'static str, tokio::signal::unix::Signal)>,
    heard: Option<&'static str>,
}

#[cfg(unix)]
impl Stops {
    pub fn new() -> Result<Stops, Error> {
        use tokio::signal::unix::SignalKind;
        Stops::of(&[
            ("SIGTERM", SignalKind::terminate()),
            ("SIGHUP", SignalKind::hangup()),
            ("SIGINT", SignalKind::interrupt()),
        ])
    }

    /// For the watch, which hears the stop of its unit itself, and waits for
    /// its update to end.
    pub fn none() -> Stops {
        Stops {
            signals: Vec::new(),
            heard: None,
        }
    }

    fn of(kinds: &[(&'static str, tokio::signal::unix::SignalKind)]) -> Result<Stops, Error> {
        use tokio::signal::unix::signal;
        // Linux says them as a mask, bit n-1 for signal n.
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let ignored = (status.lines())
            .find_map(|line| line.strip_prefix("SigIgn:"))
            .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
            .unwrap_or(0);
        let mut signals = Vec::new();
        for &(name, kind) in kinds {
            if ignored & (1 << (kind.as_raw_value() - 1)) != 0 {
                continue;
            }
            let heard =
                signal(kind).map_err(|e| Error::new("io", format!("watching for a stop: {e}")))?;
            signals.push((name, heard));
        }
        Ok(Stops {
            signals,
            heard: None,
        })
    }

    fn poll(&mut self, cx: &mut std::task::Context<'_>) -> std::task::Poll<&'static str> {
        if self.heard.is_none() {
            self.heard = (self.signals.iter_mut())
                .find_map(|(name, signal)| signal.poll_recv(cx).is_ready().then_some(*name));
        }
        match self.heard {
            Some(name) => std::task::Poll::Ready(name),
            None => std::task::Poll::Pending,
        }
    }

    /// The signal that asked to stop, once one does.
    pub async fn recv(&mut self) -> &'static str {
        std::future::poll_fn(|cx| self.poll(cx)).await
    }

    /// The signal that has asked to stop by now, if one has.
    pub fn heard(&mut self) -> Option<&'static str> {
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        match self.poll(&mut cx) {
            std::task::Poll::Ready(name) => Some(name),
            std::task::Poll::Pending => None,
        }
    }
}

/// Elsewhere no upgrade runs (`linux_only`).
#[cfg(not(unix))]
pub(super) struct Stops;

#[cfg(not(unix))]
impl Stops {
    pub fn new() -> Result<Stops, Error> {
        Ok(Stops)
    }
    pub fn none() -> Stops {
        Stops
    }
    pub async fn recv(&mut self) -> &'static str {
        std::future::pending().await
    }
    pub fn heard(&mut self) -> Option<&'static str> {
        None
    }
}

/// A step of an upgrade. In a debug build a test ends the process at one:
/// `AHJO_UPGRADE_STOPS`, as `<step>=<signal>` with commas between.
#[cfg(debug_assertions)]
pub(super) fn step(name: &str) {
    let Ok(stops) = std::env::var("AHJO_UPGRADE_STOPS") else {
        return;
    };
    for (at, signal) in stops.split(',').filter_map(|stop| stop.split_once('=')) {
        if at == name {
            let _ = std::process::Command::new("kill")
                .args([&format!("-{signal}"), &std::process::id().to_string()])
                .status();
            // Until the signal has come through.
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}

#[cfg(not(debug_assertions))]
pub(super) fn step(_name: &str) {}
