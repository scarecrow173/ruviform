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
            .map_err(|_| FactoryError::from("invalid matrix declaration"))?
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

#[test]
fn matrix_rejects_non_f32_and_checks_exact_mac_and_port_bounds() {
    use ruviform_audio::typed::{GraphProcessor, MatrixError, OfflineRenderSupport};
    use ruviform_audio_core::SampleFormat;
    let stereo = fmt(48_000, ChannelLayout::Stereo);
    let rows = [row(0.5, 0.5), row(0.5, -0.5)];
    for &sample_format in SampleFormat::ALL {
        if sample_format == SampleFormat::F32 {
            continue;
        }
        let other = ruviform_audio_core::AudioFormat {
            sample_format,
            ..stereo
        };
        for (input, output) in [(stereo, other), (other, stereo)] {
            assert_eq!(
                Matrix::prepare(input, output, &rows, budget()).unwrap_err(),
                MatrixError::Format
            );
        }
    }
    for max_taps in [3, 4, 5] {
        for max_macs_per_block in [255, 256, 257] {
            let limit = MatrixBudget {
                max_taps,
                max_macs_per_block,
                ..budget()
            };
            let result = Matrix::prepare(stereo, stereo, &rows, limit);
            assert_eq!(result.is_ok(), max_taps >= 4 && max_macs_per_block >= 256);
        }
    }
    let chain = chain();
    let matrix = Matrix::prepare(stereo, stereo, &rows, budget()).unwrap();
    assert_eq!(matrix.offline_support(), OfflineRenderSupport::Unknown);
    assert!(
        matrix
            .for_node(chain.spec.node(chain.src).unwrap())
            .is_err()
    );
    let other = fmt(44_100, ChannelLayout::Stereo);
    let mismatched = Matrix::prepare(other, other, &rows, budget()).unwrap();
    assert!(
        mismatched
            .for_node(chain.spec.node(chain.proc).unwrap())
            .is_err()
    );
}

#[test]
fn rt_matrix_single_rounding_and_failed_edit_preserve_live_coefficients() {
    let c = chain();
    let g = validate(&c.spec);
    let (mut graph, mut rt) = GraphRuntime::new(&config(64), 8, 8);
    let compiler = Compiler::new(config(64));
    // The 2^-30 residue vanishes if either product is first rounded to f32.
    let mut factory = Factory([row(1. + 2f64.powi(-30), -1.), row(2., 0.)]);
    let plan = compiler
        .compile(&g, &mut factory, graph.registry(), graph.allocator(), 1)
        .unwrap();
    graph.publish(plan).unwrap();
    let mut left = [1.; 64];
    let mut right = [1.; 64];
    left[17] = f32::MAX;
    right[17] = 0.;
    right[35] = f32::NAN;
    for split in [&[64usize][..], &[1, 3, 13, 18, 29], &[1usize; 64]] {
        let mut base = 0;
        for &n in split {
            if base == 17 {
                let mut wrong_rate = |node: &NodeSpec, _: Option<&InstalledInfo>| {
                    if node.kind() != NodeKind::Processor {
                        return Ok(PrepareOutcome::Boundary);
                    }
                    let other = fmt(44_100, ChannelLayout::Stereo);
                    Matrix::prepare(other, other, &[row(0., 1.), row(1., 0.)], budget())
                        .unwrap()
                        .for_node(node)
                };
                assert!(
                    compiler
                        .compile(&g, &mut wrong_rate, graph.registry(), graph.allocator(), 2)
                        .is_err()
                );
                assert_eq!(graph.generation(), 1);
            }
            let end = base + n;
            assert_no_alloc::assert_no_alloc(|| {
                feed(&mut rt, c.src_out, &[&left[base..end], &right[base..end]]);
                rt.process(n, &RtContext::mint()).unwrap();
            });
            let out = drain(&mut rt, c.sink_in);
            for (i, (a, b)) in out[0][..n].iter().zip(&out[1]).enumerate() {
                match base + i {
                    17 => {
                        assert_eq!(a.to_bits(), f32::MAX.to_bits());
                        assert_eq!(b.to_bits(), f32::INFINITY.to_bits());
                    }
                    35 => {
                        assert!(a.is_nan());
                        assert_eq!(b.to_bits(), 2f32.to_bits());
                    }
                    _ => {
                        assert_eq!(a.to_bits(), 2f32.powi(-30).to_bits());
                        assert_eq!(b.to_bits(), 2f32.to_bits());
                    }
                }
            }
            graph.collect();
            base = end;
        }
        assert_eq!(base, 64);
        let status = graph.status().snapshot();
        assert_eq!(status.active_generation, 1);
        assert_eq!(status.fault_flags, 0);
    }
}

#[test]
fn rt_matrix_permutations_preserve_cancellation_and_skip_negative_zero() {
    use common::{conn, node, port, pref, stereo};
    use ruviform_graph::{Direction, GraphBuilder, PortFormat, PortRole};
    let quad = fmt(48_000, ChannelLayout::Quad);
    let mut b = GraphBuilder::new();
    let input = PortFormat::Audio(quad);
    let (source, from) = b.add_node(&node(
        NodeKind::Source,
        vec![port(Direction::Output, PortRole::Main, input)],
    ));
    let (proc, middle) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, input),
            port(Direction::Output, PortRole::Main, stereo()),
        ],
    ));
    let (sink, to) = b.add_node(&node(
        NodeKind::Sink,
        vec![port(Direction::Input, PortRole::Main, stereo())],
    ));
    b.connect(&conn(pref(source, from[0]), pref(proc, middle[0])));
    b.connect(&conn(pref(proc, middle[1]), pref(sink, to[0])));
    let graph = validate(&b.build());
    let (mut owner, mut rt) = GraphRuntime::new(&config(4), 8, 8);
    let compiler = Compiler::new(config(4));
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut taps = order.map(|src| Tap { src, gain: 1. }).to_vec();
        taps.push(Tap { src: 3, gain: -0. });
        let rows = [MatrixRow::Sum(taps), MatrixRow::Silence];
        let budget = MatrixBudget {
            max_frames: 4,
            max_macs_per_block: 16,
            ..budget()
        };
        let stereo = fmt(48_000, ChannelLayout::Stereo);
        assert!(
            Matrix::prepare(
                quad,
                stereo,
                &rows,
                MatrixBudget {
                    max_macs_per_block: 15,
                    ..budget
                }
            )
            .is_err()
        );
        let matrix = Matrix::prepare(quad, stereo, &rows, budget).unwrap();
        let mut factory = common::MockFactory::default();
        factory.pending.insert(proc, Box::new(matrix));
        let plan = compiler
            .compile(
                &graph,
                &mut factory,
                owner.registry(),
                owner.allocator(),
                owner.generation() + 1,
            )
            .unwrap();
        owner.publish(plan).unwrap();
        assert_no_alloc::assert_no_alloc(|| {
            feed(
                &mut rt,
                from[0],
                &[&[16_777_216.], &[1.], &[-16_777_216.], &[f32::NAN]],
            );
            rt.process(1, &RtContext::mint()).unwrap();
        });
        let out = drain(&mut rt, to[0]);
        assert_eq!(out[0][0].to_bits(), 1f32.to_bits());
        assert_eq!(out[1][0].to_bits(), 0);
        owner.collect();
    }
}

#[test]
fn rt_matrix_failed_generation_and_unknown_offline_preflight() {
    use ruviform_audio::render::{PreflightError, PreparedRender, RenderError};
    use ruviform_audio::typed::OfflineRenderSupport;
    let c = chain();
    let graph = validate(&c.spec);
    let mut factory = Factory([row(0.5, 0.5), row(1., 0.)]);
    let offline = PreparedRender::compile(&graph, &mut factory, config(4), 8, 8).unwrap();
    assert!(matches!(offline.validate_offline_capabilities(),
        Err(RenderError::Preflight(PreflightError::OfflineUnsupported { node,support: OfflineRenderSupport::Unknown })) if node == c.proc));
    let (mut owner, mut rt) = GraphRuntime::new(&config(4), 8, 8);
    let compiler = Compiler::new(config(4));
    for generation in 1..=3 {
        factory.0[0] = row(
            0.5,
            match generation {
                1 => 0.5,
                2 => -0.5,
                _ => f64::NAN,
            },
        );
        let plan = compiler.compile(
            &graph,
            &mut factory,
            owner.registry(),
            owner.allocator(),
            generation,
        );
        if generation == 3 {
            assert!(plan.is_err());
        } else {
            owner.publish(plan.unwrap()).unwrap();
        }
        let current = generation.min(2);
        assert_eq!(owner.generation(), current);
        assert_eq!(owner.status().snapshot().active_generation, generation - 1);
        let n = if generation == 1 { 4 } else { 1 };
        assert_no_alloc::assert_no_alloc(|| {
            feed(&mut rt, c.src_out, &[&[1.; 4][..n], &[-1.; 4][..n]]);
            rt.process(n, &RtContext::mint()).unwrap();
        });
        assert_eq!(owner.status().snapshot().active_generation, current);
        let out = drain(&mut rt, c.sink_in);
        assert_eq!(
            out[0][0].to_bits(),
            if generation == 1 { 0 } else { 1f32.to_bits() }
        );
        assert_eq!(&out[0][1..4], &[0.; 3]);
        assert_eq!(&out[1][..4], &[1.; 4]);
        owner.collect();
    }
}
