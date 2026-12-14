use ruviform::{
    audio::{
        AudioFormat, ChannelLayout, SampleFormat, SampleRate,
        graph::{
            Activation, Availability, ConnDef, Direction, EdgeDelay, GraphBuilder, Multiplicity,
            NodeDef, NodeKind, PortDef, PortFormat, PortRef, PortRole, ValidationError, Validator,
        },
    },
    music::time::Ppqn,
    plugin::host::{HostCommand, HostReply, PluginHost},
};

#[test]
fn issued_ports_connect_and_empty_host_stays_empty() {
    let node = |kind, direction| NodeDef {
        kind,
        ports: vec![PortDef {
            direction,
            role: PortRole::Main,
            format: PortFormat::Audio(AudioFormat {
                sample_rate: SampleRate::new(48_000).unwrap(),
                layout: ChannelLayout::Stereo,
                sample_format: SampleFormat::F32,
            }),
            multiplicity: Multiplicity::exactly(1),
            capabilities: vec![],
            availability: Availability::Always,
            activation: Activation::Enabled,
        }],
    };
    for connected in [false, true] {
        let mut b = GraphBuilder::new();
        let (src, out) = b.add_node(&node(NodeKind::Source, Direction::Output));
        let (sink, input) = b.add_node(&node(NodeKind::Sink, Direction::Input));
        if connected {
            b.connect(&ConnDef {
                from: PortRef {
                    node: src,
                    port: out[0],
                },
                to: PortRef {
                    node: sink,
                    port: input[0],
                },
                delay: EdgeDelay::Zero,
                channel_map: None,
            });
        }
        let result = Validator::validate(&b.build());
        if connected {
            assert!(result.is_ok());
        } else {
            assert!(
                result
                    .err()
                    .unwrap()
                    .errors()
                    .iter()
                    .any(|e| matches!(e, ValidationError::RequiredConnections { .. }))
            );
        }
    }
    assert!(Ppqn::new(480).is_ok());
    assert!(Ppqn::new(0).is_err());
    assert!(
        matches!(PluginHost::new().execute(HostCommand::Scan),Ok(HostReply::Scanned(d)) if d.is_empty())
    );
}
