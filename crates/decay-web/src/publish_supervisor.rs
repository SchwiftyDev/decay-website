//! The publish worker, kept alive by the process that needs it.
//!
//! The worker is the only process that holds an R2 token, so the origin reaching it over loopback is what keeps the
//! token off the public box's edge. Nothing else would start it: `install_from_site` needs it, the SCM owns the origin
//! and knows nothing about a second binary, and an operator restarting it by hand is a publish route that stops
//! answering after the first crash and stays stopped.
//!
//! So the origin supervises it, the way it supervises nothing else it does not own: start it, log the pid, poll
//! `/healthz` while it runs, and restart it with a backoff when it exits. The supervision is *inside* the origin process
//! on purpose — a worker that outlived its origin would hold the token for a deployment that is not serving, and one
//! that died with it needs no separate recovery policy.
//!
//! **Supervision is a deployment option, not a mandate.** `security.publish_worker_command` absent means an operator
//! starts the worker themselves (the drills do), and the origin only talks to whatever answers on
//! `security.publish_worker_url`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use tokio::process::Command;

use crate::shutdown::Shutdown;

/// The longest wait between restarts. A worker that has failed ten times is a configuration to read, but an origin that
/// gave up supervising it would need a person, and a person is what timeouts are for.
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// How often a running worker's health is asked about.
const HEALTH_INTERVAL: Duration = Duration::from_secs(15);
/// How long a freshly started worker is given before the first health question. It binds a socket and reads its
/// environment; anything slower than this is a refusal that the next question reports.
const STARTUP_GRACE: Duration = Duration::from_millis(800);

/// A parsed command line. Quotes group a path with spaces, and a backslash escapes the next character outside single
/// quotes; that is the whole grammar, because the alternative is `cmd /C`, which is a shell in the service.
///
/// # Errors
/// An unterminated quote, or a line that names no program.
pub fn split_command_line(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        match (quote, character) {
            (Some(open), closing) if open == closing => quote = None,
            // Inside quotes a backslash only means something when it is escaping the quote or itself: a Windows path
            // arrives in double quotes and its separators are literal, which is the reading every shell on this
            // platform has. Measured: escaping every backslash turned `E:\\Projects\\…` into `E:Projects…` and the
            // supervisor spent a minute failing to find its own child.
            (Some(open), '\\') => match characters.clone().next() {
                Some(next) if next == open || next == '\\' => {
                    characters.next();
                    word.push(next);
                }
                _ => word.push('\\'),
            },
            (Some(_), other) => word.push(other),
            (None, '"' | '\'') => {
                quote = Some(character);
                started = true;
            }
            (None, '\\') => {
                if let Some(next) = characters.next() {
                    word.push(next);
                    started = true;
                }
            }
            (None, ' ' | '\t') => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, other) => {
                word.push(other);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err(format!("unterminated quote in {line:?}"));
    }
    if started {
        words.push(word);
    }
    if words.is_empty() {
        return Err("the command line names no program".to_owned());
    }
    Ok(words)
}

/// The supervised worker, and what it has done so far.
#[derive(Debug)]
pub struct Supervisor {
    command: Vec<String>,
    health_url: String,
    /// The pid of the worker currently running, or 0.
    pid: AtomicU32,
    /// How many times the worker has been restarted after an exit, not counting the first start.
    restarts: AtomicU64,
    /// How many health questions have been answered with something other than 200.
    unhealthy: AtomicU64,
}

impl Supervisor {
    /// Build a supervisor from a command line and the worker's base URL.
    ///
    /// # Errors
    /// A command line that cannot be parsed, or a base URL that is not a loopback http origin — the same rule
    /// `security.publish_worker_url` is held to, because a supervisor that could be pointed at another machine would be
    /// a supervisor that starts a token-holding process on it.
    pub fn new(line: &str, worker_url: &str) -> Result<Arc<Self>, String> {
        // The same loopback rule the client is held to, through the same constructor: a supervisor that could start a
        // token-holding process for an address that is not this machine would be the isolation undone from the other
        // side.
        let worker = crate::data::publish_worker::PublishWorker::new(worker_url)
            .map_err(|error| format!("security.publish_worker_command: {error}"))?;
        let command = split_command_line(line)?;
        if command.is_empty() {
            return Err("security.publish_worker_command names no program".to_owned());
        }
        Ok(Arc::new(Self {
            command,
            health_url: format!("{}/healthz", worker.base()),
            pid: AtomicU32::new(0),
            restarts: AtomicU64::new(0),
            unhealthy: AtomicU64::new(0),
        }))
    }

    /// The worker's pid, or 0 between restarts.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.pid.load(Ordering::Relaxed)
    }

    /// How many restarts have happened since the origin started.
    #[must_use]
    pub fn restarts(&self) -> u64 {
        self.restarts.load(Ordering::Relaxed)
    }

    /// How many health questions answered with something other than 200.
    #[must_use]
    pub fn unhealthy(&self) -> u64 {
        self.unhealthy.load(Ordering::Relaxed)
    }

    /// Run until the origin shuts down. Each pass is: start, wait, say why it ended, wait out the backoff, start again.
    pub async fn run(self: Arc<Self>, shutdown: Shutdown) {
        self.reclaim().await;
        let mut failures: u32 = 0;
        loop {
            if shutdown.is_shutting_down() {
                return;
            }
            // `new` refuses an empty command, so this arm exists for the type rather than for a run: a supervisor
            // with nothing to spawn returns instead of spinning on a backoff it can never satisfy.
            let Some((program, arguments)) = self.command.split_first() else {
                tracing::error!("publish supervisor has no program to run");
                return;
            };
            let spawned = Command::new(program)
                .args(arguments)
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn();
            let mut child = match spawned {
                Ok(child) => child,
                Err(error) => {
                    failures = failures.saturating_add(1);
                    let wait = backoff(failures);
                    tracing::error!(program = %program, error = %error, retry_in = ?wait, "publish worker did not start");
                    if sleep_or_shutdown(wait, &shutdown).await {
                        return;
                    }
                    continue;
                }
            };
            let pid = child.id().unwrap_or(0);
            self.pid.store(pid, Ordering::Relaxed);
            tracing::info!(pid, program = %program, "publish worker started");

            let health = tokio::spawn(probe(Arc::clone(&self), shutdown.clone()));
            let exit = tokio::select! {
                status = child.wait() => Some(status),
                () = shutdown.wait() => None,
            };
            health.abort();
            match exit {
                // The origin is stopping, and the worker goes with it: a supervised child that outlived its supervisor
                // would keep a token in a process nothing would ever stop again.
                None => {
                    let _ = child.kill().await;
                    self.pid.store(0, Ordering::Relaxed);
                    tracing::info!(pid, "publish worker stopped with the origin");
                    return;
                }
                Some(Ok(status)) => {
                    self.pid.store(0, Ordering::Relaxed);
                    failures = if status.success() {
                        1
                    } else {
                        failures.saturating_add(1)
                    };
                    self.restarts.fetch_add(1, Ordering::Relaxed);
                    let wait = backoff(failures);
                    tracing::warn!(pid, ?status, restarts = self.restarts(), retry_in = ?wait,
                                   "publish worker exited; restarting");
                    if sleep_or_shutdown(wait, &shutdown).await {
                        return;
                    }
                }
                Some(Err(error)) => {
                    self.pid.store(0, Ordering::Relaxed);
                    failures = failures.saturating_add(1);
                    self.restarts.fetch_add(1, Ordering::Relaxed);
                    let wait = backoff(failures);
                    tracing::error!(pid, error = %error, retry_in = ?wait, "publish worker could not be waited for");
                    if sleep_or_shutdown(wait, &shutdown).await {
                        return;
                    }
                }
            }
        }
    }
}

impl Supervisor {
    /// Stop a worker an earlier origin left behind, and wait for its port.
    ///
    /// A killed parent does not reap its child: `taskkill /F`, a crash, an SCM stop that timed out - all leave the
    /// worker running on the loopback port the configuration names. The next origin then cannot bind its own, and the
    /// supervision would be a restart loop that only ever reports "address in use". Whatever answers on that port is, by
    /// configuration, the worker this process talks to, so the worker's own off switch is the way to make room.
    async fn reclaim(&self) {
        let Ok(client) = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .redirect(reqwest::redirect::Policy::none())
            .build()
        else {
            return;
        };
        let answers = |client: reqwest::Client, url: String| async move {
            client
                .get(url)
                .send()
                .await
                .map(|response| response.status().is_success())
                .unwrap_or(false)
        };
        if !answers(client.clone(), self.health_url.clone()).await {
            return;
        }
        let stop = self.health_url.replace("/healthz", "/shutdown");
        let _ = client.post(&stop).send().await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if !answers(client.clone(), self.health_url.clone()).await {
                tracing::warn!(url = %self.health_url,
                               "reclaimed a publish worker left behind by an earlier origin");
                return;
            }
            if tokio::time::Instant::now() >= deadline {
                tracing::error!(url = %self.health_url,
                                "a publish worker on this port will not stop, so the supervised one cannot start");
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

/// 1 s, 2 s, 4 s, … capped. A worker whose port is taken fails instantly, and a tight restart loop on it would spend
/// the machine's CPU proving the same thing.
fn backoff(failures: u32) -> Duration {
    let seconds = 1_u64 << failures.min(5);
    Duration::from_secs(seconds).min(MAX_BACKOFF)
}

/// Sleep, unless the origin stops first. `true` means the origin is stopping.
async fn sleep_or_shutdown(wait: Duration, shutdown: &Shutdown) -> bool {
    tokio::select! {
        () = tokio::time::sleep(wait) => false,
        () = shutdown.wait() => true,
    }
}

/// Ask the worker whether it is alive, once now and then every [`HEALTH_INTERVAL`].
async fn probe(supervisor: Arc<Supervisor>, shutdown: Shutdown) {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(error = %error, "no client to ask the publish worker about its health");
            return;
        }
    };
    let mut first = true;
    loop {
        if first {
            tokio::select! {
                () = tokio::time::sleep(STARTUP_GRACE) => {}
                () = shutdown.wait() => return,
            }
            first = false;
        }
        match client.get(&supervisor.health_url).send().await {
            Ok(response) if response.status().is_success() => {}
            Ok(response) => {
                supervisor.unhealthy.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(status = %response.status(), url = %supervisor.health_url,
                               "the publish worker answered its health check with a refusal");
            }
            Err(error) => {
                supervisor.unhealthy.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(error = %error, url = %supervisor.health_url,
                               "the publish worker could not be asked about its health");
            }
        }
        tokio::select! {
            () = tokio::time::sleep(HEALTH_INTERVAL) => {}
            () = shutdown.wait() => return,
        }
    }
}

/// The supervisor's line for a log a person reads at boot.
#[must_use]
pub fn describe(supervisor: &Supervisor) -> String {
    format!(
        "publish worker supervised ({} argv, health {}, pid {})",
        supervisor.command.len(),
        supervisor.health_url,
        supervisor.pid()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_keeps_a_quoted_path_together() {
        let words = split_command_line(
            r#""C:/Program Files/decay/decay-publish-worker.exe" --port 9003 --env C:/data/r2.env"#,
        )
        .expect("a quoted program is a program");
        assert_eq!(words[0], "C:/Program Files/decay/decay-publish-worker.exe");
        assert_eq!(&words[1..], ["--port", "9003", "--env", "C:/data/r2.env"]);
    }

    #[test]
    fn a_quoted_windows_path_keeps_its_separators() {
        let words =
            split_command_line(r#""E:\Projects\idk\website\target\debug\worker.exe" --port 9003"#)
                .expect("a path with separators is a path");
        assert_eq!(words[0], r"E:\Projects\idk\website\target\debug\worker.exe");
        assert_eq!(words[1], "--port");
    }

    #[test]
    fn an_escaped_quote_inside_a_quoted_word_is_one_character() {
        let words = split_command_line(r#""C:/a \"b\" c/worker.exe""#)
            .expect("an escaped quote closes nothing");
        assert_eq!(words[0], r#"C:/a "b" c/worker.exe"#);
    }

    #[test]
    fn a_command_line_refuses_an_unterminated_quote_and_an_empty_line() {
        assert!(split_command_line("\"C:/worker.exe --port 9003").is_err());
        assert!(split_command_line("   ").is_err());
    }

    #[test]
    fn supervision_refuses_a_base_that_is_not_loopback() {
        assert!(Supervisor::new("worker.exe", "http://10.0.0.5:9003").is_err());
        assert!(Supervisor::new("worker.exe", "https://127.0.0.1:9003").is_err());
        let supervisor = Supervisor::new("worker.exe", "http://127.0.0.1:9003").expect("loopback");
        assert_eq!(supervisor.health_url, "http://127.0.0.1:9003/healthz");
        assert_eq!(supervisor.restarts(), 0);
    }

    #[test]
    fn backoff_grows_then_stops_growing() {
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(2), Duration::from_secs(4));
        assert_eq!(backoff(9), MAX_BACKOFF);
    }
}
