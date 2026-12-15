#![cfg(feature = "l1-fixture")]

use ruviform_media_core::{FrameRate, MediaDuration, MediaTime, TimeBase};
use ruviform_plugin_core::{
    HostError, LifecycleState, ParamId, PlainParamValue, PluginDescriptor, PluginHandle,
    VideoProcessConfig,
};
use ruviform_plugin_host::{
    PluginHost, VideoHostCommand, VideoHostReply, VideoOutOfProcessSpec, VideoPluginHost,
};
use ruviform_video_core::{
    ColorInfo, ColorPrimaries, ColorRange, MatrixCoefficients, PixelFormat,
    TransferCharacteristics, VideoFrame,
};

#[test]
fn real_ofx_l1_admission_gain_rgba_and_terminal_reuse() {
    let descriptor = PluginDescriptor {
        id: "org.ruviform.gain",
        name: "Fixture Gain",
        vendor: "",
        version: "0.1",
        features: &[],
    };
    let mut host = PluginHost::new();
    let mut video = host.video();
    video
        .register_out_of_process(VideoOutOfProcessSpec::new(
            descriptor,
            env!("CARGO_BIN_EXE_ruviform-plugin-ofx-l1-fixture").into(),
        ))
        .unwrap();
    let config = VideoProcessConfig::new(
        PixelFormat::Rgba8,
        2,
        2,
        FrameRate::new(30_000, 1001).unwrap(),
    )
    .unwrap();
    let instantiate = || VideoHostCommand::Instantiate {
        plugin_id: descriptor.id.to_owned(),
        config,
    };
    let VideoHostReply::Instantiated { handle } = video.execute(instantiate()).unwrap() else {
        panic!("expected live OFX instance");
    };
    for command in [
        VideoHostCommand::Initialize { handle },
        VideoHostCommand::Activate { handle },
        VideoHostCommand::StartProcessing { handle },
        VideoHostCommand::SetParamValue {
            handle,
            id: ParamId(0),
            value: PlainParamValue::Double(2.0),
        },
    ] {
        assert!(matches!(video.execute(command), Ok(VideoHostReply::Ok)));
    }
    assert_eq!(
        video.lifecycle_state(handle),
        Some(LifecycleState::Processing)
    );
    assert!(matches!(
        video.execute(VideoHostCommand::GetParamValue {
            handle,
            id: ParamId(0),
        }),
        Ok(VideoHostReply::ParamValue(PlainParamValue::Double(2.0)))
    ));
    assert_rendered_fixture(&mut video, handle);
    for command in [
        VideoHostCommand::StopProcessing { handle },
        VideoHostCommand::Deactivate { handle },
        VideoHostCommand::Destroy { handle },
    ] {
        assert!(matches!(video.execute(command), Ok(VideoHostReply::Ok)));
    }
    assert_eq!(video.lifecycle_state(handle), None);
    assert_eq!(
        video
            .execute(VideoHostCommand::Initialize { handle })
            .unwrap_err(),
        HostError::InvalidHandle
    );
    let VideoHostReply::Instantiated { handle: next } = video.execute(instantiate()).unwrap()
    else {
        panic!("expected a fresh OFX instance");
    };
    assert_ne!(handle, next);
    assert!(matches!(
        video.execute(VideoHostCommand::GetParamValue {
            handle: next,
            id: ParamId(0),
        }),
        Ok(VideoHostReply::ParamValue(PlainParamValue::Double(1.0)))
    ));
    assert!(matches!(
        video.execute(VideoHostCommand::Destroy { handle: next }),
        Ok(VideoHostReply::Ok)
    ));
}

fn assert_rendered_fixture(video: &mut VideoPluginHost<'_>, handle: PluginHandle) {
    let pts = MediaTime::new(90_000, TimeBase::COMMON_90K);
    let at = MediaTime::new(45_000, TimeBase::COMMON_90K);
    let duration = Some(MediaDuration::new(3003, TimeBase::COMMON_90K));
    let color = ColorInfo {
        primaries: ColorPrimaries::Bt709,
        transfer: TransferCharacteristics::Bt709,
        matrix: MatrixCoefficients::Bt709,
        range: ColorRange::Full,
        hdr: None,
    };
    let mut input = VideoFrame::new_owned(PixelFormat::Rgba8, 2, 2, pts).unwrap();
    input.plane_mut(0).unwrap().data_mut().copy_from_slice(&[
        10, 20, 30, 255, 40, 50, 60, 111, 70, 80, 90, 173, 100, 110, 120, 123,
    ]);
    input.set_duration(duration);
    input.set_color(color);
    let VideoHostReply::Rendered { frame } = video
        .execute(VideoHostCommand::Render { handle, input, at })
        .unwrap()
    else {
        panic!("missing real OFX output");
    };
    assert_eq!(
        frame.plane(0).unwrap().data(),
        &[
            20, 40, 60, 255, 80, 100, 120, 111, 140, 160, 180, 173, 200, 220, 240, 123
        ]
    );
    // OFX output PTS is the requested effect time, not the input PTS.
    assert_eq!(frame.pts(), at);
    assert_eq!(frame.duration(), duration);
    assert_eq!(frame.color(), color);
}
