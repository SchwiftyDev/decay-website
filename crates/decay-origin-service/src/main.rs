//! The origin as a Windows service: `install`, `uninstall`, `status`, `run`.
//!
//! **Why this is a second binary.** `decay-web` is a console program, and the plan's item 0b says the origin has to
//! survive a reboot with no console session and restart itself when it dies. A console program started by the Service
//! Control Manager is a 1053 ("did not respond in a timely fashion") and nothing else; a scheduled task can restart a
//! program but the service manager is what the operator already uses for Postgres and the tunnel, and `sc failure` is a
//! recovery policy rather than a timer. So the service host lives here, beside the site, and it does one thing: own the
//! SCM conversation and hand the actual serving to `decay_web::app::serve_until`.
//!
//! **Why not in `decay-web` itself.** The workspace forbids `unsafe_code` outright (`[workspace.lints.rust]`), and a
//! service entry point cannot avoid it: `define_windows_service!` must emit an `extern "system"` callback, and capturing
//! the console into a log file is `SetStdHandle`. Weakening a project-wide `forbid` for one binary would make the
//! guarantee worth less than the binary, so the exception is a crate of its own - the only crate in the workspace that
//! may write `unsafe`, and it writes as little of it as the platform allows.
//!
//! **The log is a file, because a service has no console.** `--log` redirects stdout and stderr to a file before the
//! subscriber is installed, so every line `decay-web` would have printed to a terminal lands where the operator can read
//! it after the reboot. Without it a stopped origin would be a service with an empty event log and no reason in it.
//!
//! Usage:
//!
//! ```text
//! decay-origin install --config <production.toml> --log <origin.log> [--depends decaypgtest]
//! decay-origin uninstall
//! decay-origin status
//! decay-origin run --config <production.toml>     (the SCM entry point; a shell gets a sentence, not a daemon)
//! decay-origin panel --config <production.toml>   (the operator page on 127.0.0.1:9002)
//! ```
//!
//! @requirements F-24

#![windows_subsystem = "console"]

#[cfg(windows)]
mod panel;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use decay_web::cli::init_logging;
use decay_web::config::Settings;
use decay_web::shutdown::Shutdown;

#[cfg(windows)]
use windows_service::{
    define_windows_service,
    service::{
        ServiceAccess, ServiceControl, ServiceControlAccept, ServiceDependency,
        ServiceErrorControl, ServiceExitCode, ServiceInfo, ServiceStartType, ServiceState,
        ServiceStatus, ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};

/// The service's own name: what `sc query`, `sc failure` and the event log call it.
#[cfg(windows)]
const SERVICE_NAME: &str = "decayorigin";
/// The name a person sees in `services.msc`.
#[cfg(windows)]
const DISPLAY_NAME: &str = "Decay origin";
#[cfg(windows)]
const DESCRIPTION: &str = "The Decay website origin: the pages, the accounts and the publish endpoint. Depends on the database service.";

/// How long a stop is allowed to take before the host stops waiting for its own worker. The server's graceful shutdown
/// finishes in-flight requests, and a reboot that waits for a hung request is a reboot that never happens.
#[cfg(windows)]
const STOP_GRACE: Duration = Duration::from_secs(30);

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("decay-origin: {message}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut arguments = std::env::args_os().skip(1);
    let verb = arguments.next().ok_or_else(usage)?;
    let rest: Vec<OsString> = arguments.collect();
    match verb.to_str() {
        Some("install") => install(&rest),
        Some("uninstall") => uninstall(),
        Some("status") => status(),
        Some("serve") => serve_foreground(&rest),
        Some("panel") => panel_command(&rest),
        Some("run") => run_service(&rest),
        _ => Err(usage()),
    }
}

fn usage() -> String {
    "usage: decay-origin install --config <file> --log <file> [--env <file>] [--depends <service>]\n\
     \x20      decay-origin uninstall\n\
     \x20      decay-origin status\n\
     \x20      decay-origin serve --config <file> [--env <file>]   (foreground, for a console)\n\
     \x20      decay-origin run --config <file> --log <file> [--env <file>]   (started by the Service Control Manager)\n\
     \x20      decay-origin panel --config <file> [--env <file>] [--port 9002] [--data <dir>] [--no-open]   (the operator page)"
        .to_owned()
}

/// The flags this host understands. Parsed by hand because there are three of them and a CLI framework would be a
/// dependency the service manager does not need.
#[derive(Debug, Default)]
struct Flags {
    config: Option<PathBuf>,
    log: Option<PathBuf>,
    env_file: Option<PathBuf>,
    workdir: Option<PathBuf>,
    depends: Vec<String>,
}

impl Flags {
    fn parse(arguments: &[OsString]) -> Result<Self, String> {
        let mut flags = Self::default();
        let mut at = 0;
        while at < arguments.len() {
            let name = arguments[at].to_string_lossy();
            let value = arguments
                .get(at + 1)
                .ok_or_else(|| format!("{name} needs a value"))?;
            match name.as_ref() {
                "--config" => flags.config = Some(PathBuf::from(value)),
                "--log" => flags.log = Some(PathBuf::from(value)),
                "--env" => flags.env_file = Some(PathBuf::from(value)),
                "--workdir" => flags.workdir = Some(PathBuf::from(value)),
                "--depends" => flags.depends.push(value.to_string_lossy().into_owned()),
                other => return Err(format!("unknown argument '{other}'\n{}", usage())),
            }
            at += 2;
        }
        Ok(flags)
    }

    /// The configuration file as an absolute path. The service manager starts a process in `System32`, so a relative
    /// path that worked in a shell names a file that does not exist at boot.
    fn absolute_config(&self) -> Result<PathBuf, String> {
        let config = self
            .config
            .as_ref()
            .ok_or("this action needs --config <production.toml>")?;
        std::fs::canonicalize(config).map_err(|error| format!("{}: {error}", config.display()))
    }
}

#[cfg(not(windows))]
fn install(_arguments: &[OsString]) -> Result<(), String> {
    Err("the origin service host is a Windows program; there is no service manager here".to_owned())
}

#[cfg(not(windows))]
fn uninstall() -> Result<(), String> {
    Err("the origin service host is a Windows program; there is no service manager here".to_owned())
}

#[cfg(not(windows))]
fn status() -> Result<(), String> {
    Err("the origin service host is a Windows program; there is no service manager here".to_owned())
}

#[cfg(not(windows))]
fn run_service() -> Result<(), String> {
    Err("the origin service host is a Windows program; there is no service manager here".to_owned())
}

#[cfg(not(windows))]
fn panel_command(_arguments: &[OsString]) -> Result<(), String> {
    Err("the panel drives the Windows service manager; there is none here".to_owned())
}

/// The operator page: a loopback console for the three services, the database, the backups and the
/// log. It is a verb of this binary rather than a program of its own because the SCM conversation
/// already lives here, and because something other than the origin has to own "start the origin".
#[cfg(windows)]
fn panel_command(arguments: &[OsString]) -> Result<(), String> {
    let options = panel::Options::parse(arguments)?;
    if let Some(env_file) = &options.env_file {
        load_environment(env_file)?;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("the async runtime could not start: {error}"))?;
    runtime.block_on(panel::serve(options))
}

/// Create the service, give it a recovery policy, and start it.
///
/// The recovery policy is part of the install rather than an afterthought: a service that is installed and never
/// restarted is the same outage with a different name, so a failed `sc failure` fails the install and says why.
#[cfg(windows)]
fn install(arguments: &[OsString]) -> Result<(), String> {
    let flags = Flags::parse(arguments)?;
    let config = flags.absolute_config()?;
    let log = match &flags.log {
        Some(path) => Some(
            std::path::absolute(path).map_err(|error| format!("{}: {error}", path.display()))?,
        ),
        None => None,
    };
    let exe =
        std::env::current_exe().map_err(|error| format!("this program's own path: {error}"))?;

    let mut launch: Vec<OsString> = vec![
        OsString::from("run"),
        OsString::from("--config"),
        config.clone().into_os_string(),
    ];
    if let Some(log) = &log {
        launch.push(OsString::from("--log"));
        launch.push(log.clone().into_os_string());
    }
    let env_file = match &flags.env_file {
        Some(path) => Some(
            std::path::absolute(path).map_err(|error| format!("{}: {error}", path.display()))?,
        ),
        None => None,
    };
    if let Some(env_file) = &env_file {
        launch.push(OsString::from("--env"));
        launch.push(env_file.clone().into_os_string());
    }
    // **A service has no working directory to inherit.** The SCM starts it in `System32`, and the configuration's
    // relative paths (`assets.static_dir = "static"`) mean the directory an operator ran `decay-web serve` from. The
    // default is therefore the directory this install was run from, which is the same one, and `--workdir` overrides it
    // for a deployment that keeps its pages somewhere else.
    let workdir = match &flags.workdir {
        Some(path) => {
            std::path::absolute(path).map_err(|error| format!("{}: {error}", path.display()))?
        }
        None => {
            std::env::current_dir().map_err(|error| format!("this shell's directory: {error}"))?
        }
    };
    launch.push(OsString::from("--workdir"));
    launch.push(workdir.clone().into_os_string());

    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|error| {
        format!("cannot open the service manager (is this shell elevated?): {error}")
    })?;
    if manager
        .open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS)
        .is_ok()
    {
        return Err(format!(
            "the service '{SERVICE_NAME}' is already installed; run `decay-origin uninstall` first"
        ));
    }

    let info = ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe,
        launch_arguments: launch,
        dependencies: flags
            .depends
            .iter()
            .map(|name| ServiceDependency::Service(OsString::from(name)))
            .collect(),
        account_name: None,
        account_password: None,
    };
    let service = manager
        .create_service(
            &info,
            ServiceAccess::CHANGE_CONFIG | ServiceAccess::QUERY_STATUS | ServiceAccess::START,
        )
        .map_err(|error| format!("cannot create '{SERVICE_NAME}': {error}"))?;
    service
        .set_description(DESCRIPTION)
        .map_err(|error| format!("the service exists but its description was refused: {error}"))?;

    // Restart after 5 s, then 15 s, then 60 s; the counter resets a day after the first failure. A fourth failure in a
    // row is not retried, because a service that cannot start four times is a configuration to read rather than a
    // process to restart.
    let recovery = std::process::Command::new("sc.exe")
        .args([
            "failure",
            SERVICE_NAME,
            "reset=",
            "86400",
            "actions=",
            "restart/5000/restart/15000/restart/60000",
        ])
        .status();
    match recovery {
        Ok(state) if state.success() => {}
        Ok(state) => {
            return Err(format!(
                "`sc failure` answered {state}; the service has no recovery policy"
            ));
        }
        Err(error) => return Err(format!("`sc failure` could not run: {error}")),
    }

    service
        .start::<&str>(&[])
        .map_err(|error| format!("'{SERVICE_NAME}' was installed but did not start: {error}"))?;
    println!("installed '{SERVICE_NAME}' ({DISPLAY_NAME})");
    println!("  config   {}", config.display());
    if let Some(log) = &log {
        println!("  log      {}", log.display());
    }
    if let Some(env_file) = &env_file {
        println!("  env      {}", env_file.display());
    }
    println!("  workdir  {}", workdir.display());
    if !flags.depends.is_empty() {
        println!("  depends  {}", flags.depends.join(", "));
    }
    println!("  recovery restart after 5 s, 15 s, 60 s; counter reset after a day");
    Ok(())
}

/// Stop, then delete. A deleted service that is still running keeps its process until the next reboot, which is the
/// failure that makes an uninstall look like it worked and an old origin answer on the port.
#[cfg(windows)]
fn uninstall() -> Result<(), String> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| format!("cannot open the service manager: {error}"))?;
    let service = manager
        .open_service(
            SERVICE_NAME,
            ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE,
        )
        .map_err(|error| format!("'{SERVICE_NAME}' is not installed: {error}"))?;
    let state = service
        .query_status()
        .map_err(|error| format!("cannot read '{SERVICE_NAME}'s state: {error}"))?
        .current_state;
    if state != ServiceState::Stopped {
        service
            .stop()
            .map_err(|error| format!("cannot stop '{SERVICE_NAME}': {error}"))?;
        for _ in 0..30 {
            std::thread::sleep(Duration::from_secs(1));
            let state = service
                .query_status()
                .map_err(|error| format!("cannot read '{SERVICE_NAME}'s state: {error}"))?
                .current_state;
            if state == ServiceState::Stopped {
                break;
            }
        }
    }
    service
        .delete()
        .map_err(|error| format!("cannot delete '{SERVICE_NAME}': {error}"))?;
    println!("removed '{SERVICE_NAME}'");
    Ok(())
}

/// What the machine says about the origin, in one block a script can read.
#[cfg(windows)]
fn status() -> Result<(), String> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| format!("cannot open the service manager: {error}"))?;
    let service = manager
        .open_service(
            SERVICE_NAME,
            ServiceAccess::QUERY_STATUS | ServiceAccess::QUERY_CONFIG,
        )
        .map_err(|error| format!("'{SERVICE_NAME}' is not installed: {error}"))?;
    let status = service
        .query_status()
        .map_err(|error| format!("cannot read '{SERVICE_NAME}'s state: {error}"))?;
    println!("{SERVICE_NAME}: {:?}", status.current_state);
    if let Ok(config) = service.query_config() {
        println!("  runs     {}", config.executable_path.display());
        println!("  start    {:?}", config.start_type);
        if !config.dependencies.is_empty() {
            let names: Vec<String> = config
                .dependencies
                .iter()
                .map(|name| match name {
                    ServiceDependency::Service(name) => name.to_string_lossy().into_owned(),
                    ServiceDependency::Group(name) => format!("group {}", name.to_string_lossy()),
                })
                .collect();
            println!("  depends  {}", names.join(", "));
        }
    }
    Ok(())
}

#[cfg(windows)]
define_windows_service!(ffi_service_main, origin_service_main);

/// The SCM entry point. Started from a shell it is a 1063 with a sentence, because a person who types `run` wants to
/// know why it did not work rather than a process that answers nothing.
#[cfg(windows)]
fn run_service(arguments: &[OsString]) -> Result<(), String> {
    // **The service's arguments are its command line, and the dispatcher never sees them again.** The SCM starts this
    // process with the `ImagePath` it was given, so `argv[1..]` are `run --config ... --log ... --env ...`; `ServiceMain`
    // itself is handed the service name and nothing else (measured 2026-11-29). Keeping the command line here is what
    // lets the service find its configuration without a registry reader or a second copy of the paths.
    let _ = SERVICE_ARGUMENTS.set(arguments.to_vec());
    service_dispatcher::start(SERVICE_NAME, ffi_service_main).map_err(|error| {
        format!(
            "the Service Control Manager did not start this program ({error}); `run` is the service's own entry point - \
             use `install`, or `decay-web serve` for a console session"
        )
    })
}

#[cfg(windows)]
fn origin_service_main(_arguments: Vec<OsString>) {
    if let Err(message) = dispatch_service() {
        // The subscriber may not be installed yet, and this is the line an operator reads when it is not.
        eprintln!("decay-origin: {message}");
    }
}

/// The arguments this process was started with, kept by [`run_service`] before the dispatcher took the thread.
#[cfg(windows)]
static SERVICE_ARGUMENTS: std::sync::OnceLock<Vec<OsString>> = std::sync::OnceLock::new();

/// The service's flags, from the command line the SCM started it with.
#[cfg(windows)]
fn service_flags() -> Result<Flags, String> {
    let arguments = SERVICE_ARGUMENTS.get().ok_or(
        "the service was started without its command line; reinstall it with `decay-origin install`",
    )?;
    Flags::parse(arguments)
}

/// Own the SCM conversation, and hand the serving to the site.
#[cfg(windows)]
fn dispatch_service() -> Result<(), String> {
    let flags = service_flags()?;
    let config = flags.absolute_config()?;
    if let Some(log) = &flags.log {
        redirect_output(log)?;
    }
    if let Some(env_file) = &flags.env_file {
        load_environment(env_file)?;
    }
    if let Some(workdir) = &flags.workdir {
        std::env::set_current_dir(workdir)
            .map_err(|error| format!("{}: {error}", workdir.display()))?;
    }
    let settings =
        Settings::load(&config).map_err(|error| format!("{}: {error}", config.display()))?;
    init_logging(&settings).map_err(|error| error.to_string())?;

    let shutdown = Shutdown::new();
    let (sender, receiver) = channel::<ServiceControl>();
    let handler_shutdown = shutdown.clone();
    let status_handle = service_control_handler::register(SERVICE_NAME, move |control| {
        if matches!(control, ServiceControl::Stop | ServiceControl::Shutdown) {
            // The signal is the service's, not the process's: triggering here means a stop that arrived before the
            // worker loop noticed still shuts the server down gracefully.
            handler_shutdown.trigger();
        }
        let _ = sender.send(control);
        ServiceControlHandlerResult::NoError
    })
    .map_err(|error| format!("cannot register the service control handler: {error}"))?;

    let mut status = ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::StartPending,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::from_secs(30),
        process_id: None,
    };
    status_handle
        .set_service_status(status.clone())
        .map_err(|error| format!("cannot report StartPending: {error}"))?;

    let worker_shutdown = shutdown.clone();
    let mut worker = Some(std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|error| format!("the async runtime could not start: {error}"))?;
        runtime
            .block_on(decay_web::app::serve_until(settings, worker_shutdown))
            .map_err(|error| error.to_string())
    }));

    // Running means "the worker is alive", which is the most the host can promise without a readiness hook: the
    // listeners bind inside the worker, and a bind that fails ends the worker inside this grace.
    std::thread::sleep(Duration::from_secs(1));
    if worker
        .as_ref()
        .is_some_and(std::thread::JoinHandle::is_finished)
    {
        let message = match worker.take().and_then(|handle| handle.join().ok()) {
            Some(Err(message)) => message,
            Some(Ok(())) => "the server stopped during start-up".to_owned(),
            None => "the server panicked during start-up".to_owned(),
        };
        status.current_state = ServiceState::Stopped;
        status.exit_code = ServiceExitCode::ServiceSpecific(1);
        let _ = status_handle.set_service_status(status);
        return Err(message);
    }
    status.current_state = ServiceState::Running;
    // A service always accepts an interrogate; only the two that end it are declared.
    status.controls_accepted = ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN;
    status.wait_hint = Duration::from_secs(0);
    status_handle
        .set_service_status(status.clone())
        .map_err(|error| format!("cannot report Running: {error}"))?;

    let mut checkpoint = 0_u32;
    loop {
        match receiver.recv_timeout(Duration::from_secs(5)) {
            Ok(ServiceControl::Interrogate) => {
                checkpoint = checkpoint.wrapping_add(1);
                status.checkpoint = checkpoint;
                let _ = status_handle.set_service_status(status.clone());
            }
            Ok(ServiceControl::Stop | ServiceControl::Shutdown) => {
                status.current_state = ServiceState::StopPending;
                status.controls_accepted = ServiceControlAccept::empty();
                status.wait_hint = STOP_GRACE;
                status.checkpoint = 0;
                let _ = status_handle.set_service_status(status.clone());
                shutdown.trigger();
                let exited = worker
                    .take()
                    .is_some_and(|handle| join_within(handle, STOP_GRACE));
                status.current_state = ServiceState::Stopped;
                status.exit_code = if exited {
                    ServiceExitCode::Win32(0)
                } else {
                    ServiceExitCode::ServiceSpecific(2)
                };
                status.wait_hint = Duration::from_secs(0);
                let _ = status_handle.set_service_status(status);
                if !exited {
                    return Err(format!(
                        "the server did not stop within {} s; the process is exiting and a request may have been cut",
                        STOP_GRACE.as_secs()
                    ));
                }
                return Ok(());
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {
                if worker
                    .as_ref()
                    .is_some_and(std::thread::JoinHandle::is_finished)
                {
                    let message = match worker.take().and_then(|handle| handle.join().ok()) {
                        Some(Err(message)) => message,
                        Some(Ok(())) => "the server stopped".to_owned(),
                        None => "the server panicked".to_owned(),
                    };
                    status.current_state = ServiceState::Stopped;
                    status.exit_code = ServiceExitCode::ServiceSpecific(1);
                    let _ = status_handle.set_service_status(status);
                    return Err(message);
                }
                checkpoint = checkpoint.wrapping_add(1);
                status.checkpoint = checkpoint;
                let _ = status_handle.set_service_status(status.clone());
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

/// Join a worker, or say it did not finish in time. `JoinHandle::join` has no timeout, and a service that blocks in
/// `join` never reports `Stopped`, so the wait is bounded here rather than in the server.
#[cfg(windows)]
fn join_within(worker: std::thread::JoinHandle<Result<(), String>>, limit: Duration) -> bool {
    let deadline = std::time::Instant::now() + limit;
    while std::time::Instant::now() < deadline {
        if worker.is_finished() {
            let _ = worker.join();
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Serve in the foreground, with the same start-up the service has but no SCM.
///
/// This exists so the two halves can be told apart: when the service does not start, the question is whether the
/// configuration and the environment are right or whether the service plumbing is. `serve` answers the first without a
/// reboot, a service install or a log file, and it is what an operator runs first when the origin will not come up.
fn serve_foreground(arguments: &[OsString]) -> Result<(), String> {
    let flags = Flags::parse(arguments)?;
    let config = flags.absolute_config()?;
    if let Some(env_file) = &flags.env_file {
        load_environment(env_file)?;
    }
    let settings =
        Settings::load(&config).map_err(|error| format!("{}: {error}", config.display()))?;
    init_logging(&settings).map_err(|error| error.to_string())?;
    // `serve_until` arms Ctrl+C itself, so the console path needs no signal thread of its own.
    let shutdown = Shutdown::new();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("the async runtime could not start: {error}"))?;
    runtime
        .block_on(decay_web::app::serve_until(settings, shutdown))
        .map_err(|error| error.to_string())
}

/// Put a `KEY=value` file into this process's environment.
///
/// `data/data.bat` loads the deployment's secrets into a console's environment before starting the origin, and the
/// service manager gives it no console and no such environment. Without this the service would read a configuration
/// whose secrets are absent and refuse to boot - which is the right refusal, discovered at the wrong time. The file
/// stays where the deployment keeps it (`R-SECRETS-LOCAL`: outside the checkout), and the service is its only reader.
///
/// The format is the one `data.bat` already accepts: `KEY=value` or `export KEY=value`, `#` for a comment, and quotes
/// stripped, so one file is sourceable from bash and readable here.
pub(crate) fn load_environment(path: &Path) -> Result<(), String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!(
                "{}:{}: expected KEY=value, not '{line}'",
                path.display(),
                index + 1
            ));
        };
        let key = key.trim();
        let value = value.trim().trim_matches('"').trim_matches('\'');
        if key.is_empty() || value.is_empty() {
            continue;
        }
        // SAFETY: called from the service's start-up before the worker thread exists, so no other thread can be reading
        // the environment while it is written. `std::env::set_var` is unsafe in edition 2024 for exactly that race.
        unsafe { std::env::set_var(key, value) };
    }
    Ok(())
}

/// Send this process's stdout and stderr to a file. A service has no console, so without this every line the site
/// writes is lost between the process and the event log - which is the state an operator cannot diagnose from.
#[cfg(windows)]
fn redirect_output(log: &Path) -> Result<(), String> {
    use std::os::windows::io::AsRawHandle;

    if let Some(parent) = log.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(|error| format!("{}: {error}", log.display()))?;
    let handle = file.as_raw_handle();
    // SAFETY: `handle` is the live handle of a file this process owns for the rest of its life (the `File` is leaked
    // below), and `SetStdHandle` only stores it in the process's handle table.
    let output = unsafe { SetStdHandle(STD_OUTPUT_HANDLE, handle.cast()) };
    let error = unsafe { SetStdHandle(STD_ERROR_HANDLE, handle.cast()) };
    // The handle is now the process's, not this stack frame's: closing the `File` would leave stdout pointing at a
    // handle that no longer refers to anything.
    std::mem::forget(file);
    if output == 0 || error == 0 {
        return Err(format!(
            "{}: the standard handles could not be redirected",
            log.display()
        ));
    }
    Ok(())
}

#[cfg(windows)]
const STD_OUTPUT_HANDLE: u32 = -11_i32 as u32;
#[cfg(windows)]
const STD_ERROR_HANDLE: u32 = -12_i32 as u32;

// Declared here rather than pulled from a crate: one function, one constant each, and the alternative is a dependency
// whose version has to agree with `windows-service`'s for no reason this file cares about.
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetStdHandle(which: u32, handle: *mut core::ffi::c_void) -> i32;
}
