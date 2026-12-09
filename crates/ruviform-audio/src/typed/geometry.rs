//! Compile-time processor I/O geometry declarations.
//!
//! The typed compiler can validate a processor only when the processor
//! declares the buffer shape it requires. `Unspecified` keeps the existing
//! dynamic contract: the compiler binds the typed node as declared and the
//! processor owns any runtime adaptation or rejection. Exact declarations
//! are compile-time contracts and are validated before a plan can publish.

/// Geometry a [`crate::typed::GraphProcessor`] requires from its typed node.
///
/// This metadata is non-RT compile/publish contract data. It is not read on
/// the audio callback path.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum ProcessorIoGeometry {
    /// No exact geometry is declared. The compiler cannot validate the
    /// processor beyond the graph's port-to-port format rules.
    #[default]
    Unspecified,
    /// Exactly one planar-f32 audio input and one planar-f32 audio output
    /// at the same sample rate, with fixed channel counts and a fixed
    /// maximum callback frame bound.
    PlanarF32SingleInputSingleOutput {
        /// Required channel count of the single audio input port.
        input_channels: usize,
        /// Required channel count of the single audio output port.
        output_channels: usize,
        /// Maximum callback frames the processor was prepared to accept.
        max_frames: usize,
    },
}
