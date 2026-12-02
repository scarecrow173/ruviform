//! Headless oracle matrix for the rf#1131 L1 endpoint detach receipt API.
//!
//! The fixture child is this package's `l1-test-worker`; every assertion goes
//! through the public `PluginHost` surface, not the internal L1 facade.

use std::ffi::OsString;

use ruviform_audio_core::SampleRate;
use ruviform_plugin_core::{PluginDescriptor, ProcessConfig};
use ruviform_plugin_host::{
    ENDPOINT_DETACH_RECEIPT_CAPACITY, EndpointBounds, EndpointDetachStatus, EndpointDetachToken,
    EndpointDetachUnknown, EndpointDetachUnobservability, HostCommand, HostReply, OutOfProcessSpec,
    PluginEndpoint, PluginHandle, PluginHost,
};

const WORKER_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.l1-test-worker",
    name: "L1 Test Worker",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};

fn host_with_worker() -> PluginHost {
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(
        WORKER_DESCRIPTOR,
        OsString::from(env!("CARGO_BIN_EXE_l1-test-worker")),
    ))
    .unwrap();
    host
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

fn config() -> ProcessConfig {
    ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap()
}

fn drive_to_processing(host: &mut PluginHost, handle: PluginHandle) {
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: config(),
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
}

fn stop_deactivate_destroy(host: &mut PluginHost, handle: PluginHandle) {
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

fn bounds() -> EndpointBounds {
    EndpointBounds {
        max_frames: 512,
        channels: 2,
    }
}

fn attach(host: &mut PluginHost, handle: PluginHandle) -> (PluginEndpoint, EndpointDetachToken) {
    let endpoint = host.prepare_endpoint(handle, bounds()).unwrap();
    let token = endpoint
        .detach_token()
        .expect("an L1 endpoint must carry its detach token");
    (endpoint, token)
}

fn processing_instance() -> (PluginHost, PluginHandle) {
    let mut host = host_with_worker();
    let handle = instantiate(&mut host);
    drive_to_processing(&mut host, handle);
    (host, handle)
}

#[test]
fn success_requires_exact_leg_return_before_destroy() {
    let (mut host, handle) = processing_instance();
    let (endpoint, token) = attach(&mut host, handle);

    let pending = host.endpoint_detach_receipt(token);
    assert_eq!(pending.token, token);
    assert_eq!(
        pending.status,
        EndpointDetachStatus::Unobserved(EndpointDetachUnobservability::ReturnPending)
    );

    drop(endpoint);
    let receipt = host.endpoint_detach_receipt(token);
    assert_eq!(receipt.status, EndpointDetachStatus::Success);
    let finalized = host.finalize_endpoint_detach_receipt(token);
    assert_eq!(finalized.status, EndpointDetachStatus::Success);

    stop_deactivate_destroy(&mut host, handle);
    let after_destroy = host.endpoint_detach_receipt(token);
    assert_eq!(after_destroy.status, EndpointDetachStatus::Success);
}

#[test]
fn same_generation_reattach_has_distinct_receipts() {
    let (mut host, handle) = processing_instance();
    let (first_endpoint, first_token) = attach(&mut host, handle);
    drop(first_endpoint);

    // No query interleaves: prepare_endpoint must harvest the first return
    // before resetting the instance's per-attach bookkeeping.
    let (second_endpoint, second_token) = attach(&mut host, handle);
    assert_ne!(first_token, second_token);
    assert_eq!(first_token.slot(), second_token.slot());
    assert_eq!(
        first_token.instance_generation(),
        second_token.instance_generation()
    );
    assert_ne!(
        first_token.attach_sequence(),
        second_token.attach_sequence()
    );
    assert_eq!(
        host.endpoint_detach_receipt(first_token).status,
        EndpointDetachStatus::Success
    );

    drop(second_endpoint);
    assert_eq!(
        host.endpoint_detach_receipt(second_token).status,
        EndpointDetachStatus::Success
    );
    stop_deactivate_destroy(&mut host, handle);
}

#[test]
fn destroy_before_return_is_failure_and_post_destroy_return_is_not_success() {
    let (mut host, handle) = processing_instance();
    let (endpoint, token) = attach(&mut host, handle);

    // The endpoint object is still alive through the instance-generation
    // teardown. Destroy must close the receipt as failure, not wait for it.
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
    assert_eq!(
        host.endpoint_detach_receipt(token).status,
        EndpointDetachStatus::Failure(
            ruviform_plugin_host::EndpointDetachFailure::DestroyedBeforeReturn
        )
    );

    drop(endpoint);
    assert_eq!(
        host.endpoint_detach_receipt(token).status,
        EndpointDetachStatus::Failure(
            ruviform_plugin_host::EndpointDetachFailure::DestroyedBeforeReturn
        )
    );
}

#[test]
fn finalize_before_return_closes_the_observation_window() {
    let (mut host, handle) = processing_instance();
    let (endpoint, token) = attach(&mut host, handle);

    let finalized = host.finalize_endpoint_detach_receipt(token);
    assert_eq!(
        finalized.status,
        EndpointDetachStatus::Unobserved(EndpointDetachUnobservability::FinalizedBeforeReturn)
    );

    drop(endpoint);
    assert_eq!(
        host.endpoint_detach_receipt(token).status,
        EndpointDetachStatus::Unobserved(EndpointDetachUnobservability::FinalizedBeforeReturn)
    );
    stop_deactivate_destroy(&mut host, handle);
}

#[test]
fn wrong_instance_wrong_generation_foreign_and_forged_tokens_are_not_success() {
    let mut host = host_with_worker();
    let first = instantiate(&mut host);
    let other = instantiate(&mut host);
    drive_to_processing(&mut host, first);
    drive_to_processing(&mut host, other);

    let (first_endpoint, first_token) = attach(&mut host, first);
    let wrong_instance = EndpointDetachToken::from_parts(
        first_token.host_run(),
        other.slot(),
        other.generation(),
        first_token.attach_sequence(),
    );
    assert_eq!(
        host.endpoint_detach_receipt(wrong_instance).status,
        EndpointDetachStatus::Unknown(EndpointDetachUnknown::UnknownToken)
    );

    drop(first_endpoint);
    assert_eq!(
        host.endpoint_detach_receipt(first_token).status,
        EndpointDetachStatus::Success
    );
    stop_deactivate_destroy(&mut host, first);

    let next = instantiate(&mut host);
    drive_to_processing(&mut host, next);
    let (next_endpoint, next_token) = attach(&mut host, next);
    assert_eq!(first_token.slot(), next_token.slot());
    assert_ne!(
        first_token.instance_generation(),
        next_token.instance_generation()
    );

    let wrong_generation = EndpointDetachToken::from_parts(
        next_token.host_run(),
        next_token.slot(),
        first_token.instance_generation(),
        next_token.attach_sequence(),
    );
    assert_eq!(
        host.endpoint_detach_receipt(wrong_generation).status,
        EndpointDetachStatus::Unknown(EndpointDetachUnknown::UnknownToken)
    );

    let foreign = EndpointDetachToken::from_parts(
        next_token.host_run().wrapping_add(1),
        next_token.slot(),
        next_token.instance_generation(),
        next_token.attach_sequence(),
    );
    assert_eq!(
        host.endpoint_detach_receipt(foreign).status,
        EndpointDetachStatus::Unknown(EndpointDetachUnknown::ForeignToken)
    );

    let forged = EndpointDetachToken::from_parts(
        next_token.host_run(),
        next_token.slot(),
        next_token.instance_generation(),
        u64::MAX,
    );
    assert_eq!(
        host.endpoint_detach_receipt(forged).status,
        EndpointDetachStatus::Unknown(EndpointDetachUnknown::UnknownToken)
    );

    drop(next_endpoint);
    stop_deactivate_destroy(&mut host, next);
    stop_deactivate_destroy(&mut host, other);
}

#[test]
fn bounded_retention_evicts_to_expired() {
    let (mut host, handle) = processing_instance();
    let mut first_token = None;
    for index in 0..=ENDPOINT_DETACH_RECEIPT_CAPACITY {
        let (endpoint, token) = attach(&mut host, handle);
        if index == 0 {
            first_token = Some(token);
        }
        drop(endpoint);
    }

    assert_eq!(
        host.endpoint_detach_receipt(first_token.unwrap()).status,
        EndpointDetachStatus::Unknown(EndpointDetachUnknown::Expired)
    );
    stop_deactivate_destroy(&mut host, handle);
}
