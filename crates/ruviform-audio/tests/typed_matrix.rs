mod common;
use common::{chain, config, drain, feed, fmt, validate};
use ruviform_audio::typed::{
    ChannelMatrixProcessor as Matrix, Compiler, FactoryError, GraphRuntime, InstalledInfo,
    MatrixBudget, MatrixRow, NodeFactory, PrepareOutcome, Tap,
};
use ruviform_audio_core::ChannelLayout;
use ruviform_graph::{NodeKind, NodeSpec};
use ruviform_rt::RtContext;

#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

fn budget() -> MatrixBudget {
    MatrixBudget {
        max_frames: 64,
        max_inputs: 6,
        max_outputs: 2,
        max_taps: 4,
        max_macs_per_block: 256,
    }
}
fn row(a: f64, b: f64) -> MatrixRow {
    MatrixRow::Sum(vec![Tap { src: 1, gain: b }, Tap { src: 0, gain: a }])
}

struct Factory([MatrixRow; 2]);
impl NodeFactory for Factory {
    fn prepare(
        &mut self,
        node: &NodeSpec,
        _: Option<&InstalledInfo>,
    ) -> Result<PrepareOutcome, FactoryError> {
        if node.kind() != NodeKind::Processor {
            return Ok(PrepareOutcome::Boundary);
        }
        let stereo = fmt(48_000, ChannelLayout::Stereo);
        Matrix::prepare(stereo, stereo, &self.0, budget())
            .unwrap()
            .for_node(node)
    }
}
#[test]
fn rt_matrix_signed_sums_no_stale_rows_or_gain_limit() {
    let c = chain();
    let g = validate(&c.spec);
    let (mut graph, mut rt) = GraphRuntime::new(&config(64), 8, 8);
    let compiler = Compiler::new(config(64));
    let mut factory = Factory([row(0.5, 0.5), row(0.5, -0.5)]);
    let mut left = [0.; 64];
    left[..3].copy_from_slice(&[1., 0., 1.]);
    let mut right = [0.; 64];
    right[..3].copy_from_slice(&[0., 1., -1.]);
    for generation in 1..=2 {
        if generation == 2 {
            factory = Factory([row(2., 0.), MatrixRow::Silence]);
            right[0] = f32::NAN;
        }
        let plan = compiler
            .compile(
                &g,
                &mut factory,
                graph.registry(),
                graph.allocator(),
                generation,
            )
            .unwrap();
        assert_eq!(plan.installs.len(), 1);
        assert_eq!(plan.plan.total_latency, 0);
        graph.publish(plan).unwrap();
        for frames in [3, 1, 64] {
            feed(&mut rt, c.src_out, &[&left[..frames], &right[..frames]]);
            assert_no_alloc::assert_no_alloc(|| rt.process(frames, &RtContext::mint())).unwrap();
            let result = drain(&mut rt, c.sink_in);
            let n = frames.min(3);
            let expected = if generation == 1 {
                [[0.5, 0.5, 0.], [0.5, -0.5, 1.]]
            } else {
                [[2., 0., 2.], [0.; 3]]
            };
            for (out, want) in result.iter().zip(expected) {
                assert_eq!(&out[..n], &want[..n]);
                assert!(out[n..frames].iter().all(|v| v.to_bits() == 0));
            }
            graph.collect();
        }
        rt.process(3, &RtContext::mint()).unwrap();
        assert!(
            drain(&mut rt, c.sink_in)
                .iter()
                .all(|ch| ch[..3].iter().all(|v| v.to_bits() == 0))
        );
        graph.collect();
    }
}
#[test]
fn matrix_limits_and_shapes() {
    let stereo = fmt(48_000, ChannelLayout::Stereo);
    let rows = [row(1., 1.), row(1., 1.)];
    for b in [
        MatrixBudget {
            max_frames: 0,
            ..budget()
        },
        MatrixBudget {
            max_frames: usize::MAX,
            ..budget()
        },
        MatrixBudget {
            max_taps: 3,
            ..budget()
        },
        MatrixBudget {
            max_inputs: 1,
            ..budget()
        },
        MatrixBudget {
            max_outputs: 1,
            ..budget()
        },
        MatrixBudget {
            max_macs_per_block: 255,
            ..budget()
        },
    ] {
        assert!(Matrix::prepare(stereo, stereo, &rows, b).is_err());
    }
    assert!(Matrix::prepare(stereo, fmt(44_100, ChannelLayout::Stereo), &rows, budget()).is_err());
    assert!(Matrix::prepare(stereo, stereo, &rows[..1], budget()).is_err());
    for bad in [
        MatrixRow::Sum(vec![]),
        MatrixRow::Sum(vec![Tap { src: 2, gain: 1. }]),
        MatrixRow::Sum(vec![Tap { src: 0, gain: 1. }; 2]),
        row(1., f64::NAN),
    ] {
        assert!(Matrix::prepare(stereo, stereo, &[bad, MatrixRow::Silence], budget()).is_err());
    }
    let mono = fmt(48_000, ChannelLayout::Mono);
    let duplicate = MatrixRow::Sum(vec![Tap { src: 0, gain: 1. }]);
    Matrix::prepare(mono, stereo, &[duplicate.clone(), duplicate], budget()).unwrap();
    Matrix::prepare(
        fmt(48_000, ChannelLayout::FivePointOne),
        stereo,
        &[
            MatrixRow::Sum(vec![Tap { src: 5, gain: 1. }]),
            MatrixRow::Silence,
        ],
        budget(),
    )
    .unwrap();
}

#[test]
fn rt_matrix_mono_duplication_and_surround_remap() {
    use common::{conn, node, port, pref, stereo};
    use ruviform_graph::{Direction, GraphBuilder, PortFormat, PortRole};
    for (layout, sources) in [
        (ChannelLayout::Mono, [0, 0]),
        (ChannelLayout::FivePointOne, [5, 2]),
    ] {
        let input = fmt(48_000, layout);
        let input_format = PortFormat::Audio(input);
        let mut builder = GraphBuilder::new();
        let (source, from) = builder.add_node(&node(
            NodeKind::Source,
            vec![port(Direction::Output, PortRole::Main, input_format)],
        ));
        let (proc, middle) = builder.add_node(&node(
            NodeKind::Processor,
            vec![
                port(Direction::Input, PortRole::Main, input_format),
                port(Direction::Output, PortRole::Main, stereo()),
            ],
        ));
        let (sink, to) = builder.add_node(&node(
            NodeKind::Sink,
            vec![port(Direction::Input, PortRole::Main, stereo())],
        ));
        builder.connect(&conn(pref(source, from[0]), pref(proc, middle[0])));
        builder.connect(&conn(pref(proc, middle[1]), pref(sink, to[0])));
        let rows = sources.map(|src| MatrixRow::Sum(vec![Tap { src, gain: 1. }]));
        let mut factory = common::MockFactory::default();
        factory.pending.insert(
            proc,
            Box::new(
                Matrix::prepare(input, fmt(48_000, ChannelLayout::Stereo), &rows, budget())
                    .unwrap(),
            ),
        );
        let (mut graph, mut rt) = GraphRuntime::new(&config(64), 8, 8);
        let plan = Compiler::new(config(64))
            .compile(
                &validate(&builder.build()),
                &mut factory,
                graph.registry(),
                graph.allocator(),
                1,
            )
            .unwrap();
        graph.publish(plan).unwrap();
        let pcm: Vec<_> = (1..=6u16).map(|v| [f32::from(v), -f32::from(v)]).collect();
        let refs: Vec<_> = pcm
            .iter()
            .take(layout.channels() as usize)
            .map(<[_; 2]>::as_slice)
            .collect();
        feed(&mut rt, from[0], &refs);
        assert_no_alloc::assert_no_alloc(|| rt.process(2, &RtContext::mint())).unwrap();
        for (plane, src) in drain(&mut rt, to[0]).iter().zip(sources) {
            assert_eq!(&plane[..2], &pcm[usize::from(src)]);
        }
    }
}
