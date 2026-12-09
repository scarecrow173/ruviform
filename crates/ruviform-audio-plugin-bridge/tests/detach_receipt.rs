//! Production-bridge surface for the rf#1131 L1 endpoint detach token.
//!
//! The L1 child is launched through `cargo run` because this package cannot
//! use `CARGO_BIN_EXE_l1-test-worker` for another package's binary. Cargo's
//! own diagnostics stay on stderr; the wire protocol remains the worker's
//! stdout/stdin pair.

use std::ffi::OsString;
use std::time::Duration;

use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_plugin_bridge::{AttachConfig, attach};
use ruviform_media_core::{DeliveryPolicy, ScheduleBudget, TimeBase};
use ruviform_plugin_core::{BusDescriptor, BusDirection, BusRole, PluginDescriptor, ProcessConfig};
use ruviform_plugin_host::{
    EndpointBounds, EndpointDetachStatus, EndpointDetachUnobservability, HostCommand, HostError,
    HostReply, OutOfProcessSpec, PluginHandle, PluginHost,
};

const WORKER_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.l1-test-worker",
    name: "L1 Test Worker",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};

const BUSES: [BusDescriptor; 2] = [
    BusDescriptor {
        direction: BusDirection::Input,
        layout: ChannelLayout::Stereo,
        name: "Main In",
        role: BusRole::Main,
        enabled: true,
    },
    BusDescriptor {
        direction: BusDirection::Output,
        layout: ChannelLayout::Stereo,
        name: "Main Out",
        role: BusRole::Main,
        enabled: true,
    },
];

fn cargo_worker_spec() -> OutOfProcessSpec {
    let mut spec = OutOfProcessSpec::new(WORKER_DESCRIPTOR, OsString::from("cargo"));
    spec.args = [
        "run",
        "--quiet",
        "--locked",
        "-p",
        "ruviform-plugin-host",
        "--bin",
        "l1-test-worker",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    // The first cold build of the fixture can exceed the normal ten-second
    // spawn budget. The protocol itself is unchanged; this only admits the
    // package-boundary build the test cannot perform through CARGO_BIN_EXE.
    spec.spawn_timeout = Duration::from_secs(120);
    spec
}

fn register_out_of_process_or_report(host: &mut PluginHost) {
    let Err(error) = host.register_out_of_process(cargo_worker_spec()) else {
        return;
    };
    if let HostError::SpawnFailed { diagnostics_id, .. } = &error {
        eprintln!(
            "l1 spawn diagnostics {}: {:?}",
            diagnostics_id,
            host.diagnostics_query(*diagnostics_id)
        );
    }
    panic!("register_out_of_process failed: {error:?}");
}

fn instantiate(host: &mut PluginHost) -> PluginHandle {
    match host
        .execute(HostCommand::Instantiate {
            plugin_id: WORKER_DESCRIPTOR.id.to_owned(),
        })
        .unwrap()
    {
        HostReply::Instantiated { handle } => handle,
        _ => panic!("unexpected instantiate reply"),
    }
}

#[test]
fn production_attach_exposes_l1_detach_token_and_node_drop_completes_it() {
    let mut host = PluginHost::new();
    register_out_of_process_or_report(&mut host);
    let handle = instantiate(&mut host);
    host.execute(HostCommand::Initialize { handle }).unwrap();
    let process_config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 128, 128).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: process_config,
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();

    let attached = attach(
        &mut host,
        handle,
        &AttachConfig {
            buses: BUSES.to_vec(),
            port_format: AudioFormat {
                sample_rate: SampleRate::new(48_000).unwrap(),
                layout: ChannelLayout::Stereo,
                sample_format: SampleFormat::F32,
            },
            bounds: EndpointBounds {
                max_frames: 128,
                channels: 2,
            },
            process_config,
            frame_base: TimeBase::sample_rate(48_000).unwrap(),
            policy: DeliveryPolicy::Exact,
            budget: ScheduleBudget::default(),
            input: None,
        },
    )
    .expect("production bridge attach");

    let token = attached
        .control
        .endpoint_detach_token()
        .expect("L1 production attach must expose the detach token");
    assert_eq!(token.slot(), handle.slot());
    assert_eq!(token.instance_generation(), handle.generation());
    assert_eq!(
        host.endpoint_detach_receipt(token).status,
        EndpointDetachStatus::Unobserved(EndpointDetachUnobservability::ReturnPending)
    );

    drop(attached.node);
    assert_eq!(
        host.endpoint_detach_receipt(token).status,
        EndpointDetachStatus::Success
    );

    drop(attached.control);
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}
