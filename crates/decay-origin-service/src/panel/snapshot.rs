//! What the panel shows: the SCM's answers, the origin's health, the public monitor's record, the
//! database's row counts, the backup folder and the tail of `origin.log`.
//!
//! Every collector here is pure or blocking-with-a-small-bound. The page refreshes every few
//! seconds, so a collector that can hang has to become a sentence rather than a spinner - the
//! waiting budgets live with the network probes in `actions.rs`, and these functions only read the
//! machine's own state.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::SystemTime;

use serde::Serialize;
use windows_service::Error;
use windows_service::service::{ServiceAccess, ServiceStartType, ServiceState};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

/// The three services in the order `data.bat` starts them: the cluster the origin reads, the tunnel
/// the edge reaches, then the origin itself. Stopping runs this list backwards, for the same reason.
pub const SERVICES: [&str; 3] = ["decaypgtest", "Cloudflared", "decayorigin"];

/// How many lines of `origin.log` the page shows.
pub const LOG_LINES: usize = 120;

/// The tail window read from the log. A five-second refresh must not read a file that has grown to
/// megabytes since the last rebuild, so only the last quarter-megabyte is parsed.
const TAIL_WINDOW: u64 = 256 * 1024;

/// One service, as the page prints it.
#[derive(Clone, Debug, Serialize)]
pub struct ServiceRow {
    /// The service's own name.
    pub name: &'static str,
    /// `running`, `stopped`, the pending states, or `absent` when it is not installed here.
    pub state: String,
    /// `auto`, `demand`, and so on.
    pub start_type: String,
    /// The service's process, when it has one.
    pub pid: Option<u32>,
    /// Whether this prompt may start and stop it.
    pub controllable: bool,
    /// Why it is in this state, or why it could not be read.
    pub note: Option<String>,
}

/// A single probe: what happened, in one sentence.
#[derive(Clone, Debug, Serialize)]
pub struct Check {
    /// `Some(true)` when the probe answered as it should, `None` when it was not attempted.
    pub ok: Option<bool>,
    /// The sentence under the mark.
    pub detail: String,
}

/// The external monitor's record, from `https://d8.ie/status.json`.
#[derive(Clone, Debug, Default, Serialize)]
pub struct PublicRow {
    /// The monitor's own verdict.
    pub ok: Option<bool>,
    /// When it last checked.
    pub checked_at: Option<String>,
    /// The origin half of its answer.
    pub origin: Option<String>,
    /// The backup half of its answer.
    pub backup: Option<String>,
    /// Why the record could not be read.
    pub error: Option<String>,
}

/// Row counts from the cluster the origin is configured against.
#[derive(Clone, Debug, Default, Serialize)]
pub struct DatabaseRow {
    /// Whether the query answered.
    pub reachable: bool,
    /// Accounts, including the platform's own system row.
    pub accounts: Option<i64>,
    /// Live web sessions.
    pub sessions: Option<i64>,
    /// Published and draft experiences.
    pub experiences: Option<i64>,
    /// Why the query did not answer.
    pub error: Option<String>,
}

/// One sealed archive.
#[derive(Clone, Debug, Serialize)]
pub struct BackupFile {
    /// The file name.
    pub name: String,
    /// Its size on disk.
    pub bytes: u64,
    /// How long ago it was written.
    pub age_secs: u64,
}

/// The backup folder.
#[derive(Clone, Debug, Default, Serialize)]
pub struct BackupsRow {
    /// Where the folder is.
    pub dir: String,
    /// How many archives are kept.
    pub count: usize,
    /// The newest one.
    pub newest: Option<BackupFile>,
    /// Why the folder could not be read.
    pub error: Option<String>,
}

/// The action that is running, if one is.
#[derive(Clone, Debug, Serialize)]
pub struct RunningRow {
    /// What it is doing.
    pub action: String,
    /// How long it has been doing it.
    pub for_secs: u64,
}

/// The last action that finished.
#[derive(Clone, Debug, Serialize)]
pub struct OutcomeRow {
    /// What it did.
    pub action: String,
    /// Whether it worked.
    pub ok: bool,
    /// How long ago it finished.
    pub ago_secs: u64,
    /// What it said.
    pub lines: Vec<String>,
}

/// Everything the page renders.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Snapshot {
    /// Whether this prompt can start and stop services.
    pub elevated: bool,
    /// The three services.
    pub services: Vec<ServiceRow>,
    /// The origin's own `/healthz`, on loopback.
    pub origin: Check,
    /// The external monitor's record.
    pub public: PublicRow,
    /// Row counts.
    pub database: DatabaseRow,
    /// The backup folder.
    pub backups: BackupsRow,
    /// The tail of `origin.log`.
    pub log: Vec<String>,
    /// The action in flight.
    pub running: Option<RunningRow>,
    /// The action that finished last.
    pub last: Option<OutcomeRow>,
}

impl Default for Check {
    fn default() -> Self {
        Self {
            ok: None,
            detail: "not checked".to_owned(),
        }
    }
}

impl Check {
    /// A probe that could not run.
    #[must_use]
    pub fn unavailable(detail: impl Into<String>) -> Self {
        Self {
            ok: None,
            detail: detail.into(),
        }
    }
}

/// Read the three services. Blocking: every call is a synchronous SCM round trip.
#[must_use]
pub fn service_rows() -> Vec<ServiceRow> {
    let manager = match ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
    {
        Ok(manager) => manager,
        Err(error) => {
            let note = Some(describe_error(&error));
            return SERVICES
                .iter()
                .map(|name| ServiceRow {
                    name,
                    state: "unknown".to_owned(),
                    start_type: String::from("-"),
                    pid: None,
                    controllable: false,
                    note: note.clone(),
                })
                .collect();
        }
    };
    SERVICES
        .iter()
        .map(|name| service_row(&manager, name))
        .collect()
}

fn service_row(manager: &ServiceManager, name: &'static str) -> ServiceRow {
    // The control bits are asked for first: whether they are granted is exactly the difference
    // between a panel whose buttons work and one that only reports.
    let control = ServiceAccess::QUERY_STATUS
        | ServiceAccess::QUERY_CONFIG
        | ServiceAccess::START
        | ServiceAccess::STOP;
    if let Ok(service) = manager.open_service(name, control) {
        return describe(name, &service, true);
    }
    match manager.open_service(
        name,
        ServiceAccess::QUERY_STATUS | ServiceAccess::QUERY_CONFIG,
    ) {
        Ok(service) => describe(name, &service, false),
        Err(error) => ServiceRow {
            name,
            state: "absent".to_owned(),
            start_type: String::from("-"),
            pid: None,
            controllable: false,
            note: Some(describe_error(&error)),
        },
    }
}

fn describe(
    name: &'static str,
    service: &windows_service::service::Service,
    controllable: bool,
) -> ServiceRow {
    let status = match service.query_status() {
        Ok(status) => status,
        Err(error) => {
            return ServiceRow {
                name,
                state: "unknown".to_owned(),
                start_type: String::from("-"),
                pid: None,
                controllable,
                note: Some(describe_error(&error)),
            };
        }
    };
    let start_type = service
        .query_config()
        .map(|config| start_word(config.start_type).to_owned())
        .unwrap_or_else(|_| String::from("-"));
    ServiceRow {
        name,
        state: state_word(status.current_state).to_owned(),
        start_type,
        pid: status.process_id,
        controllable,
        note: None,
    }
}

/// A state the page can match on.
#[must_use]
pub fn state_word(state: ServiceState) -> &'static str {
    match state {
        ServiceState::Stopped => "stopped",
        ServiceState::StartPending => "starting",
        ServiceState::StopPending => "stopping",
        ServiceState::Running => "running",
        ServiceState::ContinuePending => "resuming",
        ServiceState::PausePending => "pausing",
        ServiceState::Paused => "paused",
    }
}

fn start_word(start: ServiceStartType) -> &'static str {
    match start {
        ServiceStartType::BootStart => "boot",
        ServiceStartType::SystemStart => "system",
        ServiceStartType::AutoStart => "auto",
        ServiceStartType::OnDemand => "on demand",
        ServiceStartType::Disabled => "disabled",
    }
}

/// The SCM's error, as a sentence for the page.
///
/// `OpenService` answers 1060 for a service that is not there and 5 for one this prompt may not
/// touch. Printing the raw error would make "not installed" and "not elevated" look the same, and
/// they have different fixes.
#[must_use]
pub fn describe_error(error: &Error) -> String {
    if let Error::Winapi(io) = error {
        return match io.raw_os_error() {
            Some(5) => "access denied: this prompt is not elevated".to_owned(),
            Some(1060) => "not installed".to_owned(),
            Some(1072) => "marked for deletion: reboot to clear it".to_owned(),
            _ => io.to_string(),
        };
    }
    error.to_string()
}

/// The archive folder: how many are kept and how old the newest is.
#[must_use]
pub fn backup_rows(dir: &Path) -> BackupsRow {
    let text = dir.display().to_string();
    let mut row = BackupsRow {
        dir: text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned(),
        ..BackupsRow::default()
    };
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            row.error = Some(format!("{}: {error}", dir.display()));
            return row;
        }
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".dump.gpg") {
            continue;
        }
        row.count += 1;
        let bytes = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        let age_secs = entry
            .metadata()
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|modified| now.duration_since(modified).ok())
            .map_or(0, |age| age.as_secs());
        let newer = row
            .newest
            .as_ref()
            .is_none_or(|newest| age_secs < newest.age_secs);
        if newer {
            row.newest = Some(BackupFile {
                name,
                bytes,
                age_secs,
            });
        }
    }
    row
}

/// The last `limit` lines of a file, lossily decoded.
///
/// A file this is called on is appended to by another process, so the first line of the window is
/// usually half a line and is dropped rather than shown as a truncated JSON object.
#[must_use]
pub fn tail_lines(path: &Path, limit: usize) -> Vec<String> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) => return vec![format!("{}: {error}", path.display())],
    };
    let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let windowed = len > TAIL_WINDOW;
    if windowed && file.seek(SeekFrom::End(-(TAIL_WINDOW as i64))).is_err() {
        return vec![format!("{}: could not seek to the end", path.display())];
    }
    let mut bytes = Vec::new();
    if let Err(error) = file.read_to_end(&mut bytes) {
        return vec![format!("{}: {error}", path.display())];
    }
    let mut lines: Vec<String> = String::from_utf8_lossy(&bytes)
        .lines()
        .map(str::to_owned)
        .collect();
    if windowed && !lines.is_empty() {
        lines.remove(0);
    }
    let start = lines.len().saturating_sub(limit);
    lines.split_off(start)
}

/// A duration in the unit that reads best: seconds, minutes, hours, days.
#[must_use]
pub fn format_age(seconds: u64) -> String {
    if seconds < 90 {
        return format!("{seconds} s");
    }
    let minutes = seconds / 60;
    if minutes < 90 {
        return format!("{minutes} min");
    }
    let hours = minutes as f64 / 60.0;
    if hours < 48.0 {
        return format!("{hours:.1} h");
    }
    format!("{:.1} d", hours / 24.0)
}

/// A byte count in the unit that reads best.
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 {
        return format!("{kb:.1} KiB");
    }
    format!("{:.1} MiB", kb / 1024.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn the_tail_keeps_the_last_lines_and_drops_nothing_when_short() {
        let dir = std::env::temp_dir().join(format!("decay-panel-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("origin.log");
        let mut file = std::fs::File::create(&path).expect("create");
        for index in 0..500 {
            writeln!(file, "line {index}").expect("write");
        }
        drop(file);
        let lines = tail_lines(&path, 120);
        assert_eq!(lines.len(), 120);
        assert_eq!(lines.first().map(String::as_str), Some("line 380"));
        assert_eq!(lines.last().map(String::as_str), Some("line 499"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_log_is_a_sentence_and_not_a_panic() {
        let lines = tail_lines(Path::new("no/such/origin.log"), 10);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("no/such/origin.log"));
    }

    #[test]
    fn the_backup_folder_reports_the_newest_archive_and_ignores_other_files() {
        let dir = std::env::temp_dir().join(format!("decay-panel-backups-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("notes.txt"), b"not an archive").expect("write");
        std::fs::write(dir.join("decay-20260101-000000.dump.gpg"), b"older").expect("write");
        std::fs::write(dir.join("decay-20260102-000000.dump.gpg"), b"newer").expect("write");
        let row = backup_rows(&dir);
        assert_eq!(row.count, 2);
        let newest = row.newest.expect("newest");
        assert!(newest.name.starts_with("decay-"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ages_and_sizes_switch_units_at_the_right_places() {
        assert_eq!(format_age(9), "9 s");
        assert_eq!(format_age(600), "10 min");
        assert_eq!(format_age(7_200), "2.0 h");
        assert_eq!(format_age(90 * 3_600), "3.8 d");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(26_161), "25.5 KiB");
    }
}
