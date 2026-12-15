#![doc = include_str!("../README.md")]

#[cfg(feature = "audio")]
pub mod audio {
    pub mod fixture {
        pub use ruviform_audio_core::SampleRate;
        pub use ruviform_audio_test::pcm::{PcmFixture, PcmPattern, PcmScenario, PcmSegment};
    }
    pub mod oracle {
        pub use ruviform_audio_test::oracle::{PcmCompare, pcm_assert_eq, pcm_reference_block};
    }
    pub mod virtual_clock {
        pub use ruviform_audio_test::clock::{
            JitterSpec, VirtualClock, VirtualClockConfig, VirtualClockDriver,
        };
    }
    pub mod device {
        pub use ruviform_audio_test::backend::{
            DeviceSpec, ScriptedBackend, StreamFault, StreamScript,
        };
    }
}
#[cfg(feature = "audio")]
pub mod midi {
    pub mod trace {
        pub use ruviform_audio_test::midi::{
            MidiCue, MidiScenario, MidiTrace, MidiTraceConfig, run_midi_trace,
        };
    }
}
#[cfg(feature = "audio")]
pub mod evidence {
    pub use ruviform_audio_test::{
        CaseResult, EnvironmentKind, RunMetadata, RunParameters, VerificationLevel,
    };
}
#[cfg(feature = "ui")]
pub mod ui {
    pub mod scenario {
        pub use ruviform_ui_test::{
            CaseId, GuiAction, RunId, ScenarioCapability, ScenarioDriver, ScenarioError,
            ScenarioId, ScenarioOutcome, ScenarioReport, ScenarioSpec, ScenarioTarget,
            ScenarioVerdict, SemanticGuiTest, TargetQuery, run_scenario,
        };
    }
    pub mod inspect {
        pub use ruviform_ui_test::scenario::inspect::{
            InspectGuiTest, SemanticId, SemanticNode, SemanticTree,
        };
    }
    pub mod driver {
        pub use ruviform_ui_test::FakeGuiTest;
    }
}
