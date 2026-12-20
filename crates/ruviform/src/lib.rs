//! Opt-in SDK; all public types are the original owning crates' types.
#[cfg(feature = "media-time")]
pub mod media {
    pub mod time {
        pub use ruviform_media_core::{MediaDuration, MediaTime, Rounding, TimeBase};
    }
    #[cfg(feature = "media-io")]
    pub mod io {
        pub use ruviform_media_core::StreamId;
        pub use ruviform_media_io::{
            Capabilities, CodecId, DecodeMode, Decoder, Demuxer, Error, ErrorKind, Frame,
            MediaSource, Packet, PacketFlags, StreamInfo,
        };
    }
    #[cfg(feature = "media-reader")]
    pub mod reader {
        pub use ruviform_media_reader::{
            EngineFrame, FrameMap, ReadOutcome, SourceFrame, SourceReader,
        };
    }
    #[cfg(feature = "media-writer")]
    pub mod writer {
        pub use ruviform_media_io::{Encoder, MediaSink, Muxer};
    }
    #[cfg(any(
        feature = "codec-avi",
        feature = "codec-symphonia",
        feature = "codec-wav",
        feature = "codec-rf64-read"
    ))]
    pub mod codec {
        #[cfg(feature = "codec-avi")]
        pub mod avi {
            pub use ruviform_io_avi::{AviDemuxer, capabilities, open_demuxer};
        }
        #[cfg(feature = "codec-symphonia")]
        pub mod symphonia {
            #[cfg(feature = "codec-opus")]
            pub use ruviform_io_symphonia::{OpusCanonicalDecoder, UntrimmedOpusDemuxer};
            pub use ruviform_io_symphonia::{SymphoniaDemuxer, capabilities, open_demuxer};
        }
        /// Non-RT. RF64 input and WAV output are independently selectable.
        #[cfg(any(feature = "codec-wav", feature = "codec-rf64-read"))]
        pub mod wav {
            #[cfg(feature = "codec-wav")]
            pub use ruviform_io_wav::{
                BextMetadata, BextTimeReference, NativeF64WavWriter, WavContainer, WavEncoder,
                WavMuxer, WavOutputSpec, WavReceipt, WavSizePlan, WavWriteOptions, capabilities,
                make_encoder, open_muxer, plan_wav,
            };
            #[cfg(feature = "codec-rf64-read")]
            pub use ruviform_io_wav::{Rf64Facts, Rf64PcmReader};
        }
    }
}
#[cfg(feature = "audio-core")]
pub mod audio {
    pub use ruviform_audio_core::{
        AudioBuffer, AudioFormat, BufferSpec, ChannelLayout, SampleFormat, SampleRate,
    };
    #[cfg(feature = "audio-analysis")]
    pub mod analysis {
        pub use ruviform_audio_analysis::{LevelMeter, SpectrumAnalyzer, WaveformPeaks};
    }
    #[cfg(feature = "audio-analysis")]
    pub mod dsp {
        pub use ruviform_dsp::Window;
    }
    #[cfg(feature = "audio-engine")]
    pub mod graph {
        pub use ruviform_graph::{
            Activation, Availability, ConnDef, Direction, EdgeDelay, GraphBuilder, Multiplicity,
            NodeDef, NodeKind, PortDef, PortFormat, PortRef, PortRole, ValidatedGraph,
            ValidationError, Validator,
        };
    }
    #[cfg(feature = "audio-engine")]
    pub mod engine {
        pub use ruviform_audio::typed::{Compiler, CompilerConfig, GraphRuntime, PreparedPlan};
    }
    /// Non-RT enumeration; an OS host additionally requires `audio-device`.
    #[cfg(feature = "audio-device-port")]
    pub mod device {
        pub use ruviform_audio_core::device::{
            Device, DeviceEnumerator, DeviceError, DeviceResult,
        };
    }
}
#[cfg(feature = "numeric")]
pub mod numeric {
    pub use ruviform_numeric::Error;
    pub mod fft {
        pub use ruviform_numeric::fft::{Fft, FftPlan, FftWorkspace};
    }
    /// Periodic f64 windows, distinct from symmetric f32 audio windows.
    pub mod window {
        pub use ruviform_numeric::window::Window;
    }
    /// Allocate a complete transform or prepare one workspace per worker.
    pub mod stft {
        pub use ruviform_numeric::stft::{StftMatrix, StftPlan, StftWorkspace, stft};
    }
    /// Signed template correlation; the plan also exposes window energy.
    pub mod correlation {
        pub use ruviform_numeric::corr::{CorrelationPlan, CorrelationWorkspace, NccCurve, ncc};
    }
}
#[cfg(any(feature = "music", feature = "midi-device-port"))]
pub mod music {
    #[cfg(feature = "music")]
    pub mod time {
        pub use ruviform_media_core::{BeatPosition, Ppqn, TempoMap};
    }
    #[cfg(feature = "music")]
    pub mod transport {
        pub use ruviform_media_core::{
            ClockEpochId, EngineFrame, PlanGeneration, TransportSnapshot,
        };
    }
    /// Non-RT enumeration; a system backend additionally requires `midi-device`.
    #[cfg(feature = "midi-device-port")]
    pub mod midi {
        pub use ruviform_audio_core::device::{DeviceError, DeviceResult};
        pub use ruviform_audio_core::midi_input::{MidiInputEnumerator, MidiInputPort};
        pub use ruviform_audio_core::midi_output::{MidiOutputEnumerator, MidiOutputPort};
    }
}
#[cfg(feature = "plugin-host")]
pub mod plugin {
    pub mod host {
        pub use ruviform_plugin_host::{
            HostCommand, HostError, HostReply, OutOfProcessSpec, PluginHost,
        };
    }
}
#[cfg(any(feature = "ui", feature = "visualization"))]
pub mod ui {
    #[cfg(feature = "ui")]
    pub mod view {
        pub use ruviform_ui::view::{
            AttachEpoch, AttachEpochAllocator, ComponentKey, ComponentSpec, SplitSpec, ViewError,
            ViewHost, ViewSpec,
        };
    }
    #[cfg(feature = "ui")]
    pub mod window {
        pub use ruviform_ui::{
            DriverEvent, WindowCapabilities, WindowDriver, WindowId, WindowLifecycle, WindowSpec,
        };
    }
    #[cfg(feature = "ui")]
    pub mod docking {
        pub use ruviform_ui::view::{SplitterLimits, SplitterRange};
        pub use ruviform_ui::{
            Axis, DockChange, DockDestination, DockMountReceipt, DockNode, DockOperation, DockPath,
            DockProjection, DockProjectionError, DockRelocationError, DockRelocator, DockTarget,
            DockTree, DockView, DockWorkspace, DropZone, LayoutSnapshot, MoveReport,
            ViewInstanceId,
        };
    }
    #[cfg(feature = "visualization")]
    pub mod visualization {
        pub use ruviform_viz::{
            FrameGrid, Spectrogram, TileRequest, Viewport, VizError, WaveformLod,
        };
    }
}
#[cfg(feature = "script")]
pub mod script {
    pub use ruviform_script::{
        AnalyzeRequest, AnalyzeResult, ExecutionBudget, ScriptAnalyzer, ScriptBackend,
        ScriptBackendRegistry, ScriptSession, SessionConfig,
    };
}
#[cfg(any(
    feature = "script-luau",
    feature = "audio-device",
    feature = "midi-device",
    feature = "plugin-clap",
    feature = "plugin-vst3"
))]
pub mod adapters {
    #[cfg(feature = "script-luau")]
    pub mod luau {
        pub use ruviform_script_luau::{LuauAnalyzer, LuauAnalyzerOptions, LuauBackend};
    }
    #[cfg(feature = "audio-device")]
    pub mod audio {
        pub use ruviform_audio_device::{Host, HostId, available_host_ids, default_host, host};
    }
    #[cfg(feature = "midi-device")]
    pub mod midi {
        pub use ruviform_midi_device::{SystemBackend, backend};
    }
    #[cfg(feature = "plugin-clap")]
    pub mod clap {
        pub use ruviform_plugin_clap::host::{ClapHostError, ClapLibrary, ClapPluginFactory};
    }
    #[cfg(feature = "plugin-vst3")]
    pub mod vst3 {
        pub use ruviform_plugin_vst3::host::{Vst3HostError, Vst3Library, Vst3PluginFactory};
    }
}
