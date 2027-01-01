//! The only place that knows the SDK. Whoever runs this owns the sandbox.

use std::io::Read;
use std::thread;
use std::time::Duration;

use mxc_sdk::v1::{
    self, ContainerRequest, Containment, ErrorCode, FilesystemPolicy, NetworkAction, NetworkEgressPolicy,
    NetworkIngressPolicy, NetworkPolicy, SpawnOptions, UiPolicy, configs::ProcessContainerConfig,
};

use crate::job::{Process, line, system};
use crate::wire::Asked;
use crate::{Event, Why};

pub enum Out<'a> {
    Event(Event),
    Text { is_error: bool, bytes: &'a [u8] },
}

/// Everything that is not named here is denied: no network in any direction, no windows, no clipboard, and no capability but the
/// keys to its own places, which mean nothing to Windows.
fn request(asked: &Asked) -> ContainerRequest {
    let Asked { plan, keys } = asked;
    let words: Vec<String> = std::iter::once(&plan.program).chain(&plan.arguments).cloned().collect();
    let scratch = plan.directory.clone();
    let mut container = ProcessContainerConfig::default();
    container.capabilities.extend(keys.iter().map(|key| key.capability()));
    ContainerRequest {
        working_directory: Some(scratch.clone()),
        // Without this list the SDK hands over all variables of the user, with every key in them.
        environment: Some(vec![
            // Windows does not start a contained program without these two. The second one is ours, not the user's.
            ("SYSTEMROOT".into(), system()),
            ("LOCALAPPDATA".into(), scratch.clone()),
            ("TEMP".into(), scratch.clone()),
            ("TMP".into(), scratch),
        ]),
        inherit_default_environment: Some(false),
        filesystem: Some(FilesystemPolicy {
            readwrite_paths: plan.writable.clone(),
            readonly_paths: plan.readable.clone(),
            ..Default::default()
        }),
        network: Some(NetworkPolicy {
            egress: Some(NetworkEgressPolicy { default: Some(NetworkAction::Deny), ..Default::default() }),
            ingress: Some(NetworkIngressPolicy {
                default: Some(NetworkAction::Deny),
                host_loopback: Some(NetworkAction::Deny),
            }),
            ..Default::default()
        }),
        ui: Some(UiPolicy { disable: true, ..Default::default() }),
        containment: Containment::ProcessContainer(container),
        ..ContainerRequest::new(line(&words))
    }
}

/// Builds the sandbox, runs the program in it and takes everything away again. Tells what happens as it happens. Once
/// nobody wants to know any more, the program has to go.
pub fn contain(asked: &Asked, say: &(dyn Fn(Out<'_>) -> bool + Sync)) {
    let tell = |event| say(Out::Event(event));
    if !asked.plan.is_valid() || asked.keys.is_empty() {
        tell(Event::Refused { why: Why::Malformed });
        return;
    }
    let request = request(asked);
    let why = match v1::probe(Some(&request)) {
        Ok(probe) if probe.error.is_none() && probe.tier.is_some() => None,
        Ok(probe) if probe.probes.base_container_api_present => Some(Why::Unsupported),
        Ok(_) => Some(Why::Unavailable),
        Err(_) => Some(Why::Malformed),
    };
    if let Some(why) = why {
        tell(Event::Refused { why });
        return;
    }
    if !tell(Event::Probed) {
        return;
    }
    let mut process = match v1::spawn(request, SpawnOptions::default()) {
        Ok(process) => process,
        Err(error) => {
            // Its words can hold paths and commands. Only the kind goes on.
            let why = match error.code {
                ErrorCode::BackendUnavailable => Why::Unavailable,
                ErrorCode::PolicyValidation => Why::Unsupported,
                ErrorCode::MalformedRequest => Why::Malformed,
                _ => Why::Failed,
            };
            tell(Event::Refused { why });
            return;
        }
    };
    // Nobody will answer it.
    drop(process.take_stdin());
    let streams = [(false, process.take_stdout()), (true, process.take_stderr())];
    let watched = Process::watch(process.id());
    if !tell(Event::Started { pid: process.id() }) {
        drop(process);
        tell(Event::Closed);
        return;
    }
    thread::scope(|scope| {
        for (is_error, stream) in streams {
            let Some(mut stream) = stream else { continue };
            scope.spawn(move || {
                let mut piece = vec![0; 16 << 10];
                while let Ok(length @ 1..) = stream.read(&mut piece) {
                    if !say(Out::Text { is_error, bytes: &piece[..length] }) {
                        break;
                    }
                }
            });
        }
        // Without a handle of our own this has to ask again and again.
        while !watched.as_ref().map_or_else(
            |_| {
                thread::sleep(Duration::from_millis(5));
                false
            },
            |watched| watched.has_ended_within(Duration::from_secs(1)),
        ) && matches!(process.try_wait(), Ok(None))
        {}
        if let Ok(Some(code)) = process.try_wait() {
            tell(Event::Exited { code });
        }
        // Ends what the program has left behind. The streams end with it.
        drop(process);
    });
    tell(Event::Closed);
}
