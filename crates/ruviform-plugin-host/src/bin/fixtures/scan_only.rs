//! Owned scan reply fixture. It never opens a native plugin library.

use std::ffi::OsString;
use std::io::{self, Write as _};
use std::path::Path;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use ruviform_plugin_core::scan_artifact;
use ruviform_plugin_core::wire::{self, Command, Descriptor, Message, Reply};

fn receipt(path: &Path, state: &str) {
    std::fs::write(
        path.with_extension("receipt"),
        format!("{} {state}", std::process::id()),
    )
    .unwrap();
}

fn late() -> ExitCode {
    thread::sleep(Duration::from_secs(30));
    ExitCode::SUCCESS
}

pub(super) fn run(args: Vec<OsString>) -> ExitCode {
    let (launch, _) = scan_artifact::parse_runner_args(args).unwrap();
    let selected = launch.artifact_path();
    let mode = std::fs::read_to_string(selected).unwrap();
    receipt(selected, "started");
    match mode.as_str() {
        "exit-99" => return ExitCode::from(99),
        "pre-hello" => return late(),
        _ => {}
    }

    let mut output = io::stdout().lock();
    let mut buffer = Vec::new();
    let version = if mode == "wrong-version" {
        wire::WIRE_VERSION + 1
    } else {
        wire::WIRE_VERSION
    };
    wire::write_message(
        &mut output,
        &Message::Hello {
            version,
            capabilities: 0,
        },
        &mut buffer,
    )
    .unwrap();
    if mode == "wrong-version" {
        return ExitCode::SUCCESS;
    }
    let Message::Command {
        seq,
        instance: wire::WIRE_INSTANCE_NONE,
        cmd: Command::Scan,
    } = wire::read_message(&mut io::stdin().lock(), &mut buffer).unwrap()
    else {
        panic!("only child-scoped Scan is accepted by the owned fixture")
    };
    receipt(selected, "scanned");
    if mode == "post-scan" {
        return late();
    }
    if mode == "oversized" {
        output
            .write_all(&(wire::WIRE_MAX_PAYLOAD + 1).to_le_bytes())
            .unwrap();
        output.flush().unwrap();
        return late();
    }
    let row = Descriptor {
        id: "owned-test-class".to_owned(),
        ..Descriptor::default()
    };
    let rows = match mode.as_str() {
        "duplicate" => vec![row.clone(), row],
        "empty" => Vec::new(),
        _ => vec![row],
    };
    let answer = Message::Reply {
        seq: if mode == "wrong-seq" { seq + 1 } else { seq },
        instance: wire::WIRE_INSTANCE_NONE,
        result: Ok(Reply::Scanned(rows)),
    };
    wire::write_message(&mut output, &answer, &mut buffer).unwrap();
    match mode.as_str() {
        "post-reply" => return late(),
        "extra" => wire::write_message(&mut output, &answer, &mut buffer).unwrap(),
        _ => {}
    }
    ExitCode::SUCCESS
}
