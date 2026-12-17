//! Host-side lease/capability agreement over a real IPC connection. The
//! opt-in worker checks the command payload; it does not create a window.
use ruviform_plugin_core::{ParentLease, PluginDescriptor};
use ruviform_plugin_host::{
    AttachMode, EditorOpError, EditorSessionOps, EditorSize, HostCommand, HostReply, L1EditorOps,
    OutOfProcessSpec, ParentSlotLease, PluginEditorSessions, PluginHandle, PluginHost, Support,
};

const WORKER: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.l1-test-worker",
    name: "L1 Test Worker",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};
const SIZE: EditorSize = EditorSize {
    width: 320.0,
    height: 240.0,
};

fn worker(floating: bool) -> (PluginHost, PluginHandle) {
    let mut spec = OutOfProcessSpec::new(WORKER, env!("CARGO_BIN_EXE_l1-test-worker").into());
    spec.args.push("--dock-lease-probe".into());
    if floating {
        spec.args.push("--gui-capable".into());
    }
    let mut host = PluginHost::new();
    host.register_out_of_process(spec).unwrap();
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: WORKER.id.into(),
        })
        .unwrap()
    else {
        panic!("expected instance");
    };
    host.execute(HostCommand::Initialize { handle }).unwrap();
    (host, handle)
}

#[test]
fn no_redeemer_refuses_dock_before_wire_but_keeps_standalone_floating() {
    let (mut host, handle) = worker(true);
    let id = PluginEditorSessions::new().begin_session(handle).unwrap();
    let lease = ParentSlotLease::new(8);
    let mut ops = L1EditorOps::new(&mut host, handle);
    // The worker answers InvalidValue to a null Dock parent. Unsupported
    // here is the host's refusal, not a child-side payload rejection.
    assert_eq!(
        ops.open(id, &lease, SIZE, AttachMode::Docked),
        Err(EditorOpError::Unsupported)
    );
    let pre = ops.capabilities(id).unwrap();
    assert_eq!(
        (pre.dock, pre.float),
        (Support::Unsupported, Support::Supported)
    );
    let opened = ops.open(id, &lease, SIZE, AttachMode::Floating).unwrap();
    assert_eq!(
        (opened.dock, opened.float, opened.resize),
        (Support::Unsupported, Support::Supported, Support::Supported)
    );
    assert_eq!(ops.capabilities(id), Ok(opened));
}

#[test]
fn explicit_redeemer_serves_dock_and_preserves_lease_rejection() {
    let (mut host, handle) = worker(false);
    let id = PluginEditorSessions::new().begin_session(handle).unwrap();
    let lease = ParentSlotLease::new(8);
    let mut ops = L1EditorOps::with_redeemer(
        &mut host,
        handle,
        Box::new(move |slot| {
            if *slot == lease {
                Ok(ParentLease::new(7, 42))
            } else {
                Err(EditorOpError::LeaseRejected)
            }
        }),
    );
    let pre = ops.capabilities(id).unwrap();
    assert_eq!(
        (pre.dock, pre.float),
        (Support::Supported, Support::Unsupported)
    );
    assert_eq!(
        ops.open(id, &ParentSlotLease::new(9), SIZE, AttachMode::Docked),
        Err(EditorOpError::LeaseRejected)
    );
    let opened = ops.open(id, &lease, SIZE, AttachMode::Docked).unwrap();
    assert_eq!(
        (opened.dock, opened.float, opened.resize),
        (Support::Supported, Support::Unsupported, Support::Supported)
    );
    assert_eq!(ops.capabilities(id), Ok(opened));

    // Post-open operations don't need to redeem the parent again. This
    // is how the Dock lanes drive a previously attached session.
    drop(ops);
    let mut ops = L1EditorOps::new(&mut host, handle);
    let pre = ops.capabilities(id).unwrap();
    assert_eq!(
        (pre.dock, pre.float, pre.close),
        (
            Support::Unsupported,
            Support::Unsupported,
            Support::Supported
        )
    );
    ops.close(id).unwrap();
}
