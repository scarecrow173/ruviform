//! One-shot use of the generic artifact runner, with no live instance loop.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use ruviform_plugin_core::scan_artifact::{
    self, ScanExit, measure_scan_bytes, open_scan_file, valid_descriptors,
};
use ruviform_plugin_core::wire::{self, Command, Message, Reply};
use ruviform_plugin_core::{AdapterIdentity, ArtifactSha256, PluginFactory};

pub(super) fn run<E>(
    adapter: &AdapterIdentity,
    load: impl FnOnce(&Path) -> Result<Vec<Box<dyn PluginFactory>>, E>,
    args: Vec<OsString>,
) -> ExitCode {
    match run_inner(adapter, load, args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => ExitCode::from(code as u8),
    }
}

fn run_inner<E>(
    adapter: &AdapterIdentity,
    load: impl FnOnce(&Path) -> Result<Vec<Box<dyn PluginFactory>>, E>,
    args: Vec<OsString>,
) -> Result<(), ScanExit> {
    let (launch, expected_runner) = scan_artifact::parse_runner_args(args)?;
    if launch.adapter_identity() != adapter {
        return Err(ScanExit::AdapterMismatch);
    }
    let executable = std::env::current_exe().map_err(|_| ScanExit::RunnerMismatch)?;
    if measure(&executable).map_err(|_| ScanExit::RunnerMismatch)? != expected_runner {
        return Err(ScanExit::RunnerMismatch);
    }
    let selected = launch.artifact_path();
    if &measure(selected).map_err(|_| ScanExit::InvalidArtifact)? != launch.artifact_sha256() {
        return Err(ScanExit::ArtifactMismatch);
    }

    let factories = load(selected).map_err(|_| ScanExit::Unsupported)?;
    super::validate_artifact_factories(&factories, &launch).map_err(|error| error.code)?;
    let rows: Vec<_> = factories
        .iter()
        .map(|factory| wire::Descriptor::from(factory.descriptor()))
        .collect();
    drop(factories);
    if !valid_descriptors(&rows) {
        return Err(ScanExit::InvalidReply);
    }
    exchange(rows, io::stdin().lock(), &mut io::stdout().lock())
}

fn measure(path: &Path) -> io::Result<ArtifactSha256> {
    measure_scan_bytes(open_scan_file(path)?)
}

fn exchange(
    rows: Vec<wire::Descriptor>,
    mut input: impl Read,
    output: &mut impl Write,
) -> Result<(), ScanExit> {
    let mut buffer = super::boot_validated(output, 0).map_err(|_| ScanExit::Transport)?;
    let request =
        wire::read_message(&mut input, &mut buffer).map_err(|_| ScanExit::InvalidReply)?;
    let Message::Command {
        seq,
        instance: wire::WIRE_INSTANCE_NONE,
        cmd: Command::Scan,
    } = request
    else {
        return Err(ScanExit::InvalidReply);
    };
    wire::write_message(
        output,
        &Message::Reply {
            seq,
            instance: wire::WIRE_INSTANCE_NONE,
            result: Ok(Reply::Scanned(rows)),
        },
        &mut buffer,
    )
    .map_err(|_| ScanExit::Transport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn scan_only_path_returns_one_result_after_hello() {
        let row = wire::Descriptor {
            id: "owned-test-class".to_owned(),
            ..wire::Descriptor::default()
        };
        let mut request = Vec::new();
        wire::encode(
            &Message::Command {
                seq: 21,
                instance: wire::WIRE_INSTANCE_NONE,
                cmd: Command::Scan,
            },
            &mut request,
        )
        .unwrap();
        let mut bytes = Vec::new();
        exchange(vec![row.clone()], request.as_slice(), &mut bytes).unwrap();
        let mut frames = Cursor::new(bytes);
        let mut frame = Vec::new();
        assert_eq!(
            wire::read_message(&mut frames, &mut frame).unwrap(),
            Message::Hello {
                version: wire::WIRE_VERSION,
                capabilities: 0
            }
        );
        assert_eq!(
            wire::read_message(&mut frames, &mut frame).unwrap(),
            Message::Reply {
                seq: 21,
                instance: wire::WIRE_INSTANCE_NONE,
                result: Ok(Reply::Scanned(vec![row]))
            }
        );
        assert!(!wire::read_frame(&mut frames, &mut frame).unwrap());
    }

    #[test]
    fn scan_only_worker_does_not_dispatch_create_instance() {
        let mut request = Vec::new();
        wire::encode(
            &Message::Command {
                seq: 1,
                instance: 0,
                cmd: Command::CreateInstance {
                    plugin_id: "owned-test-class".to_owned(),
                    shm_key: "not-created".to_owned(),
                    in_depth: 2,
                    out_depth: 2,
                },
            },
            &mut request,
        )
        .unwrap();
        let mut bytes = Vec::new();
        assert_eq!(
            exchange(Vec::new(), request.as_slice(), &mut bytes),
            Err(ScanExit::InvalidReply)
        );
        let mut frames = Cursor::new(bytes);
        let mut frame = Vec::new();
        assert!(matches!(
            wire::read_message(&mut frames, &mut frame),
            Ok(Message::Hello { .. })
        ));
        assert!(!wire::read_frame(&mut frames, &mut frame).unwrap());
    }
}
