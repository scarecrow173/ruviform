#[cfg(any(
    feature = "media-time",
    feature = "audio-core",
    feature = "audio-engine"
))]
macro_rules! same {
    ($api:ty,$native:ty) => {
        let _: fn($api) -> $native = std::convert::identity;
        let _: fn($native) -> $api = std::convert::identity;
    };
}
#[cfg(feature = "media-time")]
#[test]
fn owning_types_survive_export() {
    same!(
        ruviform::media::time::MediaTime,
        ruviform_media_core::MediaTime
    );
    #[cfg(feature = "audio-core")]
    same!(ruviform::audio::SampleRate, ruviform_audio_core::SampleRate);
    #[cfg(feature = "audio-engine")]
    same!(
        ruviform::audio::graph::ValidatedGraph,
        ruviform_graph::ValidatedGraph
    );
    #[cfg(feature = "media-reader")]
    same!(
        ruviform::media::reader::EngineFrame,
        ruviform_media_reader::EngineFrame
    );
    #[cfg(feature = "music")]
    same!(
        ruviform::music::transport::EngineFrame,
        ruviform_media_core::EngineFrame
    );
    #[cfg(feature = "codec-wav")]
    same!(
        ruviform::media::codec::wav::BextMetadata,
        ruviform_io_wav::BextMetadata
    );
    #[cfg(feature = "codec-wav")]
    same!(
        ruviform::media::codec::wav::BextTimeReference,
        ruviform_io_wav::BextTimeReference
    );
}
