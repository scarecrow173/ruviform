//! Honest per-backend capability declarations (M4-01/M4-05).
//!
//! `Unknown`/`Declared`/`Unavailable` are *never* treated as supported;
//! only `Verified` is. The matrix is code — the doc table derives from
//! these values, not the other way around.

use ruviform_media_core::{MidiFeature, MidiFeatureSet};

/// [`MidiFeature`]s the in-process/host wire paths (L0, L1) can carry
/// into the canonical `EventKind::Midi` vocabulary — every feature the
/// [`ruviform_media_core::MidiKind`] vocabulary represents. `SysEx` has
/// no vocabulary variant; JR timestamps live on `InputStamp`, not
/// `MidiEvent`; MPE zone allocation is an engine mechanism layered on
/// the wire protocols, not a backend delivery — all three are excluded
/// by design rather than by shortfall.
const MIDI_FEATURES_IN_PROCESS: MidiFeatureSet = MidiFeatureSet::empty()
    .with(MidiFeature::Midi1ChannelVoice)
    .with(MidiFeature::UmpMidi1ChannelVoice)
    .with(MidiFeature::UmpMidi2ChannelVoice)
    .with(MidiFeature::UmpPerNoteControllers)
    .with(MidiFeature::UmpPerNotePitchBend)
    .with(MidiFeature::UmpPerNoteManagement)
    .with(MidiFeature::UmpNoteAttributes)
    .with(MidiFeature::UmpRegisteredControllers)
    .with(MidiFeature::NoteExpression);

/// [`MidiFeature`]s the CLAP adapter delivers: channel voice from
/// both `CLAP_EVENT_MIDI` and `CLAP_EVENT_MIDI2` plus the MIDI 2.0
/// vocabulary — per-note controllers, per-note pitch bend, per-note
/// management, note attributes and registered/assignable controllers.
/// Since the Issue #317 encode slice both directions run through the
/// shared `UmpDecoder`/`UmpEncoder`: decode lands CLAP `Midi`/`Midi2`
/// payloads into the canonical kinds, and `push_events` keeps the
/// MIDI 1.0 forms for group-0 shared channel voice while everything
/// MIDI 1.0 cannot express — MIDI 2.0-only kinds, `group != 0`
/// channel voice, attribute-carrying notes — travels as a
/// `CLAP_EVENT_MIDI2` UMP MT `0x4` packet. `NoteExpression` has no
/// UMP form and stays a counted defined skip; unencodable values
/// (reserved registered per-note indices, displaced or overflowed
/// pending attributes, attributes orphaned at block end) are counted
/// defined skips too — a declared feature never hides a skip path.
const MIDI_FEATURES_CLAP: MidiFeatureSet = MidiFeatureSet::empty()
    .with(MidiFeature::Midi1ChannelVoice)
    .with(MidiFeature::UmpMidi1ChannelVoice)
    .with(MidiFeature::UmpMidi2ChannelVoice)
    .with(MidiFeature::UmpPerNoteControllers)
    .with(MidiFeature::UmpPerNotePitchBend)
    .with(MidiFeature::UmpPerNoteManagement)
    .with(MidiFeature::UmpNoteAttributes)
    .with(MidiFeature::UmpRegisteredControllers);

/// [`MidiFeature`]s the VST3 adapter delivers today: MIDI 1.0 channel
/// voice only — `midi_ump` is `Unsupported` on this backend.
const MIDI_FEATURES_VST3: MidiFeatureSet =
    MidiFeatureSet::empty().with(MidiFeature::Midi1ChannelVoice);

/// How well a capability is established for a backend.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum CapabilityLevel {
    /// Proven end-to-end by executed tests on this layer/backend.
    Verified,
    /// Declared by the layer/backend but not proven — never treated
    /// as supported.
    Declared,
    /// Not established — never treated as supported.
    Unknown,
    /// Not available at this layer (e.g. L1 wire has no bus verb).
    Unavailable,
    /// Not supported by the plugin standard.
    Unsupported,
}

/// The hosting layer + plugin standard combination a capability row
/// describes.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Backend {
    /// L0 in-process host, standard-neutral.
    L0,
    /// L1 out-of-process host, standard-neutral.
    L1,
    /// The CLAP adapter (`ruviform-plugin-clap`).
    Clap,
    /// The VST3 adapter (`ruviform-plugin-vst3`).
    Vst3,
}

/// One row of the capability matrix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterCapability {
    /// Bus enumeration via `Plugin::buses`/`PluginHost::buses`.
    pub bus_enumeration: CapabilityLevel,
    /// More than one audio bus presented to processing.
    pub multi_bus: CapabilityLevel,
    /// Aux/sidechain bus roles.
    pub aux_sidechain: CapabilityLevel,
    /// Process-start-relative event delivery (`EventList`).
    pub events: CapabilityLevel,
    /// In-block transport updates (e.g. CLAP `CLAP_EVENT_TRANSPORT`).
    /// `Verified` is required to adopt the in-block path — no adapter
    /// currently qualifies.
    pub in_block_transport: CapabilityLevel,
    /// Activated `min_frames`/`max_frames` enforced on the process path.
    pub min_frames_enforced: CapabilityLevel,
    /// Save/restore state verbs.
    pub state_save_restore: CapabilityLevel,
    /// Host-mediated agreement/provenance for state capture, distinct
    /// from byte-only save/restore. `Verified` requires executed evidence
    /// for the agreement protocol on that backend; byte roundtrip alone
    /// never promotes this dimension.
    pub coordinated_state_capture: CapabilityLevel,
    /// scoped attestation に基づく offline render equivalence。
    ///
    /// この行は backend 一般の能力であり、`Verified` はその backend/標準の
    /// 全 plugin を offline exact render に使える意味ではない。instance 毎の
    /// `Verified` は scoped attestation が capture provenance付き evidence・
    /// scope・host mode に一致した場合だけであり、`state_save_restore = Verified`
    /// または byte-only save からはいかなる offline 能力も導かない。L1 の `Verified` は VST3/CLAP
    /// `test_stateful` fixture・8192-frame activation/callback・
    /// lookahead 64・48 kHz stereo・deterministic gain program に限定された
    /// 測定済み scope を表し、sub-`max_frames` split や arbitrary pluginを
    /// 含まない。rf#1071 以降、attach 時に host provenance query の
    /// descriptor/artifact/ABI/host mode/adapter revision/instance binding が
    /// 1 次元でも照合できなければ `Verified` へ投影しない。
    pub offline_render: CapabilityLevel,
    /// Crash isolation (panic/failure converges to `Failed`, host and
    /// other instances continue).
    pub crash_isolation: CapabilityLevel,
    /// Timed `ParamEvent` delivery precision (`frame_offset` inside
    /// `EventList`). `Verified` = sample-accurate path proven on this
    /// layer; `Declared` = offset preserved but block capacity caps
    /// apply (CLAP 256/block, VST3 1024/queue).
    pub param_event_precision: CapabilityLevel,
    /// Per-note/per-voice parameter targeting — `Unsupported` on every
    /// backend: `EventKind` carries no note identity and adapter
    /// note-targeting (e.g. CLAP `pckn`) collapses to global.
    pub per_note_param: CapabilityLevel,
    /// Plugin→host parameter value reporting (gestures, rescan,
    /// output parameter queues). `Declared` = the adapter supplies
    /// and collects the standard's output channel into canonical
    /// reports (`PluginProcessor::drain_output_reports`) but no
    /// host-graph consumer is wired yet; `Unavailable` = the
    /// adapter acks and drops the channel (CLAP output events) or
    /// never surfaces it.
    pub param_reporting: CapabilityLevel,
    /// Channel-voice MIDI delivery (`EventKind::Midi` → adapter event
    /// vocabulary). `Verified` = proven on this layer; `Declared` =
    /// translated with documented narrowing; `Unsupported` = the
    /// adapter drops or never receives them — never silently.
    pub midi_channel_voice: CapabilityLevel,
    /// UMP/MIDI 2.0 channel-voice input (16-bit velocity, 32-bit bend,
    /// group routing). `Declared` = accepted with explicit narrowing
    /// into the canonical representation; `Unsupported` = rejected.
    pub midi_ump: CapabilityLevel,
    /// Per-note expression vocabulary (CLAP `NoteExpression`/`NoteChoke`
    /// /`NoteEnd`, VST3 note-expression/legacy CC events). The neutral
    /// `MidiKind::NoteExpression` exists since Issue #317, but no ABI
    /// adapter translates to or from it yet — `Unsupported` remains
    /// the honest level: adoption is a defined skip, not a collapse.
    pub note_expression: CapabilityLevel,
    /// System/SysEx transport. `Unsupported` on every backend — the
    /// wire vocabulary has no variant and events are defined-skipped.
    pub midi_sysex: CapabilityLevel,
    /// [`MidiFeature`]s this backend's event path can carry into the
    /// canonical vocabulary — representability only, never delivery
    /// proof (the `midi_*` [`CapabilityLevel`] rows govern that).
    /// `NoteExpression` over the L1 wire carries `note_id = None` only;
    /// see `ruviform-plugin-core`'s wire codec for the budget rationale.
    pub midi_features: MidiFeatureSet,
    /// Free-text caveat attached to the row.
    pub notes: &'static str,
}

/// Consumer-visible support state for the opt-in
/// `l1.frame_indexed_pcm.v1` contract.
///
/// `contract` records that the contract identity is defined. Positive
/// delivery and positive attestation are separate dimensions so a defined
/// contract can never be read as implemented or verified support.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameIndexedPcmCapability {
    /// Machine-readable PCM delivery contract identity.
    pub contract_identity: &'static str,
    /// Machine-readable attestation scope identity.
    pub attestation_scope_identity: &'static str,
    /// Contract-definition state.
    pub contract: CapabilityLevel,
    /// Positive data-plane implementation state.
    pub positive_delivery: CapabilityLevel,
    /// Positive attestation state.
    pub attestation: CapabilityLevel,
    /// Free-text caveat attached to the row.
    pub notes: &'static str,
}

/// The frame-indexed PCM support row for `backend`.
///
/// In impl-s4 the contract and L1 implementation surface are declared, but
/// implementation availability is not runtime-verification evidence. No row
/// is `Verified`; positive projection remains attach-scope exact only.
///
/// **RT contract:** non-RT only — declarative metadata.
#[must_use]
pub const fn frame_indexed_pcm_v1_capability_for(backend: Backend) -> FrameIndexedPcmCapability {
    use CapabilityLevel::{Declared, Unavailable, Unsupported};
    let (contract, positive_delivery, attestation, notes) = match backend {
        Backend::L1 => (
            Declared,
            Declared,
            Declared,
            "l1.frame_indexed_pcm.v1 has an opt-in L1 implementation and exact-scope attestation seam, but implementation availability is not runtime verification, real ABI evidence, or offline-render evidence; no row is Verified",
        ),
        _ => (
            Unavailable,
            Unsupported,
            Unavailable,
            "frame-indexed PCM v1 is an L1 endpoint delivery contract, not an L0 or adapter-standard capability",
        ),
    };
    FrameIndexedPcmCapability {
        contract_identity: ruviform_plugin_core::L1_FRAME_INDEXED_PCM_V1_CONTRACT,
        attestation_scope_identity: crate::L1_FRAME_INDEXED_PCM_V1_ATTESTATION_SCOPE,
        contract,
        positive_delivery,
        attestation,
        notes,
    }
}

/// The capability row for `backend` — the matrix's single authority.
///
/// **RT contract:** non-RT only — declarative metadata.
#[must_use]
pub const fn capability_for(backend: Backend) -> AdapterCapability {
    use CapabilityLevel::{Declared, Unavailable, Unknown, Unsupported, Verified};
    match backend {
        Backend::L0 => AdapterCapability {
            bus_enumeration: Verified,
            multi_bus: Verified,
            aux_sidechain: Verified,
            events: Verified,
            in_block_transport: Declared,
            min_frames_enforced: Verified,
            state_save_restore: Verified,
            coordinated_state_capture: Verified,
            offline_render: Unknown,
            crash_isolation: Verified,
            param_event_precision: Verified,
            per_note_param: Unsupported,
            param_reporting: Unavailable,
            midi_channel_voice: Verified,
            midi_ump: Verified,
            note_expression: Unsupported,
            midi_sysex: Unsupported,
            midi_features: MIDI_FEATURES_IN_PROCESS,
            notes: "in-block transport gated on adapter evidence; none exists; coordinated capture evidence is the L0 fake-plugin foundation lane; offline render has no executed real-ABI evidence",
        },
        Backend::L1 => AdapterCapability {
            bus_enumeration: Unavailable,
            multi_bus: Verified,
            aux_sidechain: Verified,
            events: Verified,
            in_block_transport: Declared,
            min_frames_enforced: Declared,
            state_save_restore: Verified,
            coordinated_state_capture: Verified,
            offline_render: Verified,
            crash_isolation: Verified,
            param_event_precision: Verified,
            per_note_param: Unsupported,
            param_reporting: Unavailable,
            midi_channel_voice: Verified,
            midi_ump: Verified,
            note_expression: Unsupported,
            midi_sysex: Unsupported,
            midi_features: MIDI_FEATURES_IN_PROCESS,
            notes: "bus enumeration has no wire verb yet; min_frames is the child contract's responsibility; coordinated capture is Verified only for the scoped real-ABI VST3/CLAP test_stateful fixture-private opt-in seam measured through the production L1 runner path — standard state-verb-only plugins, commercial plugins in general, rf#1071 offline attestation and consumer quality promotion are outside that scope; offline render is Verified only for the scoped real-ABI VST3/CLAP test_stateful L1 baseline measured in rf#1071 (48 kHz stereo, 8192-frame activation and callback, lookahead 64, no live input, deterministic initial state captured through the rf#1072 fixture-private Agreed seam at the stable Activated boundary with capture provenance, and gain-event program whose attestation digest is re-computed from the runtime transport/event program and render input parameters before use; digest mismatch is rejected and the 128-frame sub-max split did not remain bit-exact, so both are outside the Verified scope; projection additionally requires host provenance query agreement for descriptor, loaded artifact, ABI, host mode, adapter revision, and the exact instance binding — this L1 fixture evidence must not be copied onto L0, an ABI-wide row, or commercial plugins in general",
        },
        Backend::Clap => AdapterCapability {
            bus_enumeration: Unavailable,
            multi_bus: Unavailable,
            aux_sidechain: Unavailable,
            events: Declared,
            in_block_transport: Declared,
            min_frames_enforced: Declared,
            state_save_restore: Verified,
            coordinated_state_capture: Verified,
            offline_render: Unknown,
            crash_isolation: Verified,
            param_event_precision: Declared,
            per_note_param: Unsupported,
            param_reporting: Unavailable,
            midi_channel_voice: Declared,
            midi_ump: Declared,
            note_expression: Unsupported,
            midi_sysex: Unsupported,
            midi_features: MIDI_FEATURES_CLAP,
            notes: "adapter exposes a single stereo main bus; audio-ports scanning is generalized but not exposed via Plugin::buses; CLAP_EVENT_TRANSPORT is discarded; param events capped at 256/block; pckn collapses to global; output events discarded; NoteOn/NoteOff/NoteExpression/NoteChoke/NoteEnd and MidiSysEx are defined-skipped (no neutral payload) — CLAP Midi/Midi2 decode via the shared UmpDecoder into EventKind::Midi on both directions (channel voice, per-note, attributes, banked program change, registered controllers; decode skips counted on the report path), and the canonical→CLAP push direction keeps MIDI 1.0 forms for group-0 shared channel voice only when the value is exactly representable in the byte width, while wider canonical values, MIDI 2.0-only vocabulary, group!=0 voice and same-offset attribute-carrying notes encode as CLAP_EVENT_MIDI2 UMP MT 0x4 packets through the shared UmpEncoder (note attributes bind to their note's frame offset — mismatched ones expire as counted skips; NoteExpression has no UMP form; reserved per-note indices and displaced/overflowed/orphaned attributes are counted defined skips); coordinated capture is Verified only for the scoped ruviform test_stateful fixture-private opt-in `ruviform.state-capture` seam measured over the real ABI — never a claim for standard state-verb-only or commercial plugins; offline render is not a CLAP-wide capability",
        },
        Backend::Vst3 => AdapterCapability {
            bus_enumeration: Unavailable,
            multi_bus: Unavailable,
            aux_sidechain: Unavailable,
            events: Declared,
            in_block_transport: Unsupported,
            min_frames_enforced: Declared,
            state_save_restore: Verified,
            coordinated_state_capture: Verified,
            offline_render: Unknown,
            crash_isolation: Verified,
            param_event_precision: Declared,
            per_note_param: Unsupported,
            param_reporting: Declared,
            midi_channel_voice: Declared,
            midi_ump: Unsupported,
            note_expression: Unsupported,
            midi_sysex: Unsupported,
            midi_features: MIDI_FEATURES_VST3,
            notes: "single stereo main bus; no in-block transport event vocabulary adopted — CLAP behavior is not generalized; param queues capped at 1024 points with a scan bound; outputParameterChanges/outputEvents are collected into canonical drain_output_reports (fixture-proven in-process; no graph consumer wired yet); EventKind::Midi translates both directions — note on/off/poly-pressure → Vst note events, CC/channel-pressure/pitch-bend/program-change → kLegacyMIDICCOutEvent (SDK output-reserved, used on input per de-facto host practice) — with counted defined skips (group!=0, tuning!=0, out-of-range fields, unsupported types); IMidiMapping CC→param routing is snapshot-routed at prepare; real-plugin verification remains a gate; coordinated capture is Verified only for the scoped ruviform test_stateful fixture-private opt-in `IRvfStateCapture` seam measured over the real ABI — never a claim for standard state-verb-only or commercial plugins; offline render is not a VST3-wide capability",
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The matrix assertions are one audit pass over every row —
    // splitting them would hide the cross-backend comparisons.
    #[allow(clippy::too_many_lines)]
    #[test]
    fn capability_matrix_is_honest() {
        let l0 = capability_for(Backend::L0);
        assert_eq!(l0.bus_enumeration, CapabilityLevel::Verified);
        assert_eq!(l0.multi_bus, CapabilityLevel::Verified);
        let l1 = capability_for(Backend::L1);
        assert_eq!(l1.bus_enumeration, CapabilityLevel::Unavailable);
        for backend in [Backend::L0, Backend::L1, Backend::Clap, Backend::Vst3] {
            assert_ne!(
                capability_for(backend).in_block_transport,
                CapabilityLevel::Verified,
                "no adapter may claim verified in-block transport"
            );
        }
        assert_eq!(
            capability_for(Backend::Vst3).in_block_transport,
            CapabilityLevel::Unsupported
        );
        assert_eq!(
            capability_for(Backend::L0).crash_isolation,
            CapabilityLevel::Verified
        );
        let _ = CapabilityLevel::Unknown;
        let _ = CapabilityLevel::Declared;
        for backend in [Backend::L0, Backend::L1, Backend::Clap, Backend::Vst3] {
            let row = capability_for(backend);
            assert_eq!(
                row.per_note_param,
                CapabilityLevel::Unsupported,
                "no backend may claim per-note param targeting yet"
            );
        }
        for backend in [Backend::L0, Backend::L1, Backend::Clap] {
            assert_eq!(
                capability_for(backend).param_reporting,
                CapabilityLevel::Unavailable,
                "only the VST3 adapter surfaces plugin→host reports so far"
            );
        }
        assert_eq!(
            capability_for(Backend::Vst3).param_reporting,
            CapabilityLevel::Declared,
            "Issue #253: VST3 output reporting is adapter-proven, not consumer-wired"
        );
        assert_eq!(
            capability_for(Backend::L0).param_event_precision,
            CapabilityLevel::Verified
        );
        assert_eq!(
            capability_for(Backend::Clap).param_event_precision,
            CapabilityLevel::Declared
        );
        assert_eq!(
            capability_for(Backend::Vst3).midi_channel_voice,
            CapabilityLevel::Declared,
            "Issue #253: VST3 MIDI translation is headless-proven, not real-plugin verified"
        );
        // Issue #317 — midi_features records vocabulary representability,
        // never delivery proof; SysEx/MPE/timestamps stay excluded.
        for backend in [Backend::L0, Backend::L1] {
            let features = capability_for(backend).midi_features;
            for feature in [
                MidiFeature::UmpPerNoteControllers,
                MidiFeature::UmpPerNotePitchBend,
                MidiFeature::UmpPerNoteManagement,
                MidiFeature::UmpNoteAttributes,
                MidiFeature::UmpRegisteredControllers,
                MidiFeature::NoteExpression,
            ] {
                assert!(
                    features.contains(feature),
                    "{backend:?} must represent {feature:?} in the canonical vocabulary"
                );
            }
            for feature in [
                MidiFeature::Midi1SysEx,
                MidiFeature::Midi2SysEx8,
                MidiFeature::MpeZoneAllocation,
                MidiFeature::UmpTimestamps,
            ] {
                assert!(
                    !features.contains(feature),
                    "{backend:?} must not claim {feature:?} — no vocabulary/engine boundary"
                );
            }
        }
        let clap_features = capability_for(Backend::Clap).midi_features;
        assert!(clap_features.contains(MidiFeature::UmpMidi2ChannelVoice));
        // Issue #317 encode slice — the canonical→CLAP direction now
        // delivers the MIDI 2.0 vocabulary as `CLAP_EVENT_MIDI2` UMP
        // MT `0x4` packets; `NoteExpression` alone has no UMP form.
        for feature in [
            MidiFeature::UmpPerNoteControllers,
            MidiFeature::UmpPerNotePitchBend,
            MidiFeature::UmpPerNoteManagement,
            MidiFeature::UmpNoteAttributes,
            MidiFeature::UmpRegisteredControllers,
        ] {
            assert!(
                clap_features.contains(feature),
                "CLAP must claim {feature:?} — the UmpEncoder delivers it"
            );
        }
        assert!(
            !clap_features.contains(MidiFeature::NoteExpression),
            "NoteExpression has no UMP form — a counted defined skip, \
             never a delivery claim"
        );
        for feature in [
            MidiFeature::Midi1SysEx,
            MidiFeature::Midi2SysEx8,
            MidiFeature::MpeZoneAllocation,
            MidiFeature::UmpTimestamps,
        ] {
            assert!(
                !clap_features.contains(feature),
                "CLAP must not claim {feature:?} — no vocabulary/engine boundary"
            );
        }
        let vst3_features = capability_for(Backend::Vst3).midi_features;
        assert!(vst3_features.contains(MidiFeature::Midi1ChannelVoice));
        assert!(
            !vst3_features.contains(MidiFeature::UmpMidi2ChannelVoice),
            "VST3 midi_ump is Unsupported — no UMP feature may be claimed"
        );
        assert_eq!(
            capability_for(Backend::L0).coordinated_state_capture,
            CapabilityLevel::Verified,
            "the L0 fake-plugin agreement lane is executed evidence"
        );
        assert_eq!(
            capability_for(Backend::L1).coordinated_state_capture,
            CapabilityLevel::Verified,
            "the scoped real-ABI test_stateful fixture-private seam lane is executed evidence"
        );
        for backend in [Backend::Clap, Backend::Vst3] {
            let row = capability_for(backend);
            assert_eq!(
                row.coordinated_state_capture,
                CapabilityLevel::Verified,
                "the scoped real-ABI fixture-private opt-in seam is executed evidence on this adapter"
            );
            assert!(
                row.notes.contains("test_stateful"),
                "the scoped Verified note must name the fixture-private opt-in limitation"
            );
        }
        assert_offline_render_rows_are_scoped();
    }

    #[test]
    fn frame_indexed_pcm_v1_is_declared_but_never_positive_in_impl_s4() {
        let row = frame_indexed_pcm_v1_capability_for(Backend::L1);
        assert_eq!(row.contract, CapabilityLevel::Declared);
        assert_eq!(row.positive_delivery, CapabilityLevel::Declared);
        assert_eq!(row.attestation, CapabilityLevel::Declared);
        assert_ne!(row.positive_delivery, CapabilityLevel::Verified);
        assert_ne!(row.attestation, CapabilityLevel::Verified);
        assert_eq!(
            row.contract_identity,
            ruviform_plugin_core::L1_FRAME_INDEXED_PCM_V1_CONTRACT
        );
        assert_eq!(
            row.attestation_scope_identity,
            crate::L1_FRAME_INDEXED_PCM_V1_ATTESTATION_SCOPE
        );
        for backend in [Backend::L0, Backend::Clap, Backend::Vst3] {
            assert_eq!(
                frame_indexed_pcm_v1_capability_for(backend).contract,
                CapabilityLevel::Unavailable
            );
        }
    }

    fn assert_offline_render_rows_are_scoped() {
        assert_eq!(
            capability_for(Backend::L1).offline_render,
            CapabilityLevel::Verified,
            "rf#1071 scoped VST3/CLAP real-ABI baseline evidence promotes only the L1 row"
        );
        assert!(
            capability_for(Backend::L1)
                .notes
                .contains("128-frame sub-max split did not remain bit-exact"),
            "the L1 promotion note must retain the non-invariant split boundary"
        );
        assert!(
            capability_for(Backend::L1)
                .notes
                .contains("capture provenance"),
            "the L1 offline promotion note must require scoped capture provenance"
        );
        assert!(
            capability_for(Backend::L1)
                .notes
                .contains("digest mismatch is rejected"),
            "the L1 offline promotion note must retain the runtime digest gate"
        );
        for backend in [Backend::L0, Backend::Clap, Backend::Vst3] {
            let row = capability_for(backend);
            assert_eq!(
                row.offline_render,
                CapabilityLevel::Unknown,
                "fixture-scoped L1 evidence never promotes L0 or an ABI-wide adapter row"
            );
            if row.state_save_restore == CapabilityLevel::Verified {
                assert_ne!(
                    row.offline_render,
                    CapabilityLevel::Verified,
                    "state save/restore verification never implies offline-render verification"
                );
            }
        }
    }
}
