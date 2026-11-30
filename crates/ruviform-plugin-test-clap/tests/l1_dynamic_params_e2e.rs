//! RFDP layout publications through the production CLAP ABI before activation.

#![cfg(feature = "l1-runner")]

use std::path::Path;

use ruviform_plugin_core::{
    ClearAspects, HostError, ParamFlags, ParamId, ParamNotice, ParameterEnumerationStatus,
    ParameterInvalidationReason, ParameterSnapshot, PluginDescriptor, RescanAspects,
};
use ruviform_plugin_host::{
    HostCommand, HostReply, OutOfProcessSpec, PluginHandle, PluginHost, ReportDrain,
};

fn snapshot(reply: HostReply) -> ParameterSnapshot {
    match reply {
        HostReply::ParameterSnapshot {
            status: ParameterEnumerationStatus::Current(snapshot),
        } => snapshot,
        other => panic!("expected current snapshot, got {other:?}"),
    }
}

fn assert_rows(snapshot: &ParameterSnapshot, ids: &[u32]) {
    assert_eq!(snapshot.params().len(), ids.len());
    for (row, &id) in snapshot.params().iter().zip(ids) {
        assert_eq!(row.id, ParamId(id));
        assert_eq!(row.name, if id == 0 { "Gain" } else { "Removable" });
        assert_eq!(row.unit, "");
        assert_eq!(row.min_value.to_bits(), 0_f64.to_bits());
        assert_eq!(row.max_value.to_bits(), 1_f64.to_bits());
        assert_eq!(
            row.default_value.to_bits(),
            f64::from(u8::from(id == 0)).to_bits()
        );
        assert_eq!(row.flags, ParamFlags::AUTOMATABLE);
    }
}

fn initialize_fixture() -> (PluginHost, PluginHandle) {
    let runner = Path::new(env!("CARGO_BIN_EXE_ruviform-plugin-test-clap-l1-runner"));
    assert!(runner.is_file(), "missing runner: {}", runner.display());
    let fixture = runner.parent().unwrap().join(format!(
        "{}ruviform_plugin_test_clap{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    assert!(fixture.is_file(), "missing fixture: {}", fixture.display());

    let descriptor = PluginDescriptor {
        id: "org.ruviform-test.clap-test-dynamic-params",
        name: "test_dynamic_params",
        vendor: "Ruviform Test",
        version: "0.0.0",
        features: &["audio-effect", "stereo"],
    };
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(
        descriptor,
        runner.as_os_str().to_owned(),
    ))
    .unwrap();
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: descriptor.id.to_owned(),
        })
        .unwrap()
    else {
        panic!("expected an L1 instance");
    };
    assert_eq!(
        host.execute(HostCommand::Initialize { handle }),
        Ok(HostReply::Ok)
    );
    (host, handle)
}

#[test]
#[ignore = "requires the real CLAP fixture and runner built by `mise run test-l1-real-plugin`"]
fn initialized_restore_publishes_removal_and_readd() {
    let (mut host, handle) = initialize_fixture();
    let query = HostCommand::GetParameterSnapshot { handle };
    let mut current = snapshot(host.execute(query.clone()).unwrap());
    assert_eq!(current.generation().get(), 1);
    assert_eq!(current.enumeration_revision(), 1);
    assert_rows(&current, &[0, 1]);

    let initial_state = host.execute(HostCommand::SaveState { handle }).unwrap();
    let mut notices = Vec::new();
    assert_eq!(
        host.execute(HostCommand::RestoreState {
            handle,
            bytes: b"RFDP\x01\x02\x01".to_vec(),
        }),
        Err(HostError::PluginFailed)
    );
    assert_eq!(
        host.drain_param_notices(handle, &mut notices),
        Ok(ReportDrain::Drained)
    );
    assert_eq!(notices, []);
    assert_eq!(
        host.execute(HostCommand::SaveState { handle }),
        Ok(initial_state)
    );
    assert_eq!(snapshot(host.execute(query.clone()).unwrap()), current);

    for (blob, expected_ids) in [
        (b"RFDP\x01\x02\x00", &[0, 2][..]),
        (b"RFDP\x01\x03\x00", &[0, 1, 2][..]),
    ] {
        assert_eq!(
            host.execute(HostCommand::RestoreState {
                handle,
                bytes: blob.to_vec(),
            }),
            Ok(HostReply::Ok)
        );
        assert_eq!(snapshot(host.execute(query.clone()).unwrap()), current);

        notices.clear();
        assert_eq!(
            host.drain_param_notices(handle, &mut notices),
            Ok(ReportDrain::Drained)
        );
        assert_eq!(
            notices,
            [
                ParamNotice::ClearReferences {
                    param_id: ParamId(1),
                    aspects: ClearAspects::from_bits_retain(
                        ClearAspects::AUTOMATION.bits() | ClearAspects::MODULATION.bits(),
                    ),
                },
                ParamNotice::RescanRequested {
                    aspects: RescanAspects::ALL
                },
            ]
        );
        assert_eq!(
            host.execute(query.clone()),
            Ok(HostReply::ParameterSnapshot {
                status: ParameterEnumerationStatus::Invalidated {
                    last_generation: current.generation(),
                    reason: ParameterInvalidationReason::StructuralChange,
                },
            })
        );

        let next = snapshot(
            host.execute(HostCommand::ReenumerateParameters { handle })
                .unwrap(),
        );
        assert_eq!(next.generation().get(), current.generation().get() + 1);
        assert_eq!(
            next.enumeration_revision(),
            current.enumeration_revision() + 1
        );
        assert_rows(&next, expected_ids);
        assert_eq!(snapshot(host.execute(query.clone()).unwrap()), next);
        current = next;
    }

    let unchanged = snapshot(
        host.execute(HostCommand::ReenumerateParameters { handle })
            .unwrap(),
    );
    assert_eq!(unchanged.generation(), current.generation());
    assert_eq!(
        unchanged.enumeration_revision(),
        current.enumeration_revision() + 1
    );
    assert_eq!(unchanged.params(), current.params());
    assert_eq!(
        host.execute(HostCommand::Destroy { handle }),
        Ok(HostReply::Ok)
    );
}
