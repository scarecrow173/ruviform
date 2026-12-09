//! Typed artifact-launch contract for production generic L1 runners.
//!
//! The launch contract is the narrow process boundary between a host and an
//! adapter-specific artifact runner. It carries exactly three artifact facts —
//! the explicit artifact path, the host-measured SHA-256 of that artifact, and
//! the adapter identity expected to load it — plus the fixed protocol facts of
//! the current L1 runner implementation. It carries no plugin lookup fallback,
//! no runner-directory convention and no environment-variable override.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::wire::{self, L1PcmDeliveryContract};
use crate::{PluginArtifactIdentity, sha256_hex};

/// Runner argv flag carrying the explicit plugin artifact path.
pub const L1_ARTIFACT_PATH_ARG: &str = "--ruviform-plugin-artifact";
/// Runner argv flag carrying the host-measured lowercase artifact SHA-256.
pub const L1_ARTIFACT_SHA256_ARG: &str = "--ruviform-plugin-artifact-sha256";
/// Runner argv flag carrying the expected adapter identity.
pub const L1_ADAPTER_IDENTITY_ARG: &str = "--ruviform-plugin-adapter-identity";

const LAUNCH_ARG_COUNT: usize = 6;

/// Canonical adapter/ABI identity machine token (`vst3`, `clap`, ...).
///
/// The token is validated once at construction. It intentionally remains
/// standard-neutral: this crate defines the shape, while each adapter owns the
/// concrete token it reports through provenance.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AdapterIdentity(String);

/// Validation failure for [`AdapterIdentity::new`].
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AdapterIdentityError {
    /// The identity is empty.
    Empty,
    /// The identity contains a character outside the machine-token alphabet.
    InvalidCharacter,
}

impl fmt::Display for AdapterIdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("adapter identity is empty"),
            Self::InvalidCharacter => {
                f.write_str("adapter identity is not a lowercase machine token")
            }
        }
    }
}

impl std::error::Error for AdapterIdentityError {}

impl AdapterIdentity {
    /// Constructs a validated adapter identity.
    ///
    /// Valid identities are non-empty lowercase ASCII machine tokens made of
    /// `a-z`, `0-9`, `-` and `_`.
    ///
    /// # Errors
    ///
    /// [`AdapterIdentityError::Empty`] for an empty string and
    /// [`AdapterIdentityError::InvalidCharacter`] for any other character.
    pub fn new(value: impl Into<String>) -> Result<Self, AdapterIdentityError> {
        let value = value.into();
        if value.is_empty() {
            return Err(AdapterIdentityError::Empty);
        }
        if !value
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
        {
            return Err(AdapterIdentityError::InvalidCharacter);
        }
        Ok(Self(value))
    }

    /// The identity token.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AdapterIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Canonical lowercase hexadecimal SHA-256 of one artifact byte stream.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ArtifactSha256(String);

/// Validation failure for [`ArtifactSha256::new`].
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArtifactSha256Error {
    /// The value is not exactly 64 characters long.
    InvalidLength,
    /// The value contains a character outside lowercase hexadecimal.
    InvalidCharacter,
}

impl fmt::Display for ArtifactSha256Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength => f.write_str("artifact SHA-256 is not 64 characters"),
            Self::InvalidCharacter => f.write_str("artifact SHA-256 is not lowercase hexadecimal"),
        }
    }
}

impl std::error::Error for ArtifactSha256Error {}

impl ArtifactSha256 {
    const fn from_canonical_sha256_hex(value: String) -> Self {
        Self(value)
    }

    /// Constructs a validated canonical lowercase SHA-256 hex value.
    ///
    /// # Errors
    ///
    /// [`ArtifactSha256Error::InvalidLength`] when the value is not 64
    /// characters, or [`ArtifactSha256Error::InvalidCharacter`] when a
    /// character is outside `0-9a-f`.
    pub fn new(value: impl Into<String>) -> Result<Self, ArtifactSha256Error> {
        let value = value.into();
        if value.len() != 64 {
            return Err(ArtifactSha256Error::InvalidLength);
        }
        if !value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(ArtifactSha256Error::InvalidCharacter);
        }
        Ok(Self(value))
    }

    /// The canonical lowercase hexadecimal value.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ArtifactSha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The artifact half of the production generic L1 launch contract.
///
/// Construction is typed but not a trust proof by itself: `measure` computes
/// the digest at launch construction, while the child runner independently
/// verifies the adapter-reported loaded-artifact provenance against this value
/// before it emits `Hello`. A mismatch is a process-level failure, never a
/// fallback to another path or artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct L1ArtifactLaunch {
    artifact_path: PathBuf,
    artifact_sha256: ArtifactSha256,
    adapter_identity: AdapterIdentity,
}

impl L1ArtifactLaunch {
    /// Constructs a launch from an already measured artifact identity.
    ///
    /// Prefer [`L1ArtifactLaunch::measure`] at the host registration boundary.
    /// This constructor exists for boundary parse/compare paths and for callers
    /// whose artifact digest was measured by a separate attestation step.
    #[must_use]
    pub fn new(
        artifact_path: impl Into<PathBuf>,
        artifact_sha256: ArtifactSha256,
        adapter_identity: AdapterIdentity,
    ) -> Self {
        Self {
            artifact_path: artifact_path.into(),
            artifact_sha256,
            adapter_identity,
        }
    }

    /// Measures the artifact bytes at `artifact_path` and constructs its
    /// launch contract for `adapter_identity`.
    ///
    /// # Errors
    ///
    /// Returns the artifact read error when the path cannot be read. There is
    /// no existence fallback: a missing or unreadable artifact fails here or in
    /// the child, never resolves elsewhere.
    pub fn measure(
        artifact_path: impl AsRef<Path>,
        adapter_identity: AdapterIdentity,
    ) -> std::io::Result<Self> {
        let artifact_path = artifact_path.as_ref();
        let bytes = std::fs::read(artifact_path)?;
        let artifact_sha256 = ArtifactSha256::from_canonical_sha256_hex(sha256_hex(&bytes));
        Ok(Self::new(artifact_path, artifact_sha256, adapter_identity))
    }

    /// Parses the canonical runner argv values after argv[0].
    ///
    /// The accepted shape is exactly:
    ///
    /// ```text
    /// --ruviform-plugin-artifact <path>
    /// --ruviform-plugin-artifact-sha256 <64 lowercase hex chars>
    /// --ruviform-plugin-adapter-identity <adapter-token>
    /// ```
    ///
    /// Ordering and arity are fixed so the child has one parse contract and no
    /// optional/fallback form.
    ///
    /// # Errors
    ///
    /// [`L1ArtifactLaunchParseError`] for wrong arity, wrong flags, non-UTF-8
    /// machine values, an empty path, an invalid digest or an invalid adapter
    /// token.
    pub fn parse_runner_args<I>(args: I) -> Result<Self, L1ArtifactLaunchParseError>
    where
        I: IntoIterator<Item = OsString>,
    {
        let args: Vec<OsString> = args.into_iter().collect();
        if args.len() != LAUNCH_ARG_COUNT {
            return Err(L1ArtifactLaunchParseError::malformed(
                "wrong argument count",
            ));
        }
        for (index, expected) in [
            (0, L1_ARTIFACT_PATH_ARG),
            (2, L1_ARTIFACT_SHA256_ARG),
            (4, L1_ADAPTER_IDENTITY_ARG),
        ] {
            if args[index] != expected {
                return Err(L1ArtifactLaunchParseError::malformed("unexpected flag"));
            }
        }
        if args[1].is_empty() {
            return Err(L1ArtifactLaunchParseError::malformed("empty artifact path"));
        }
        let artifact_path = PathBuf::from(&args[1]);
        let digest = args[3]
            .to_str()
            .ok_or(L1ArtifactLaunchParseError::malformed(
                "non-UTF-8 artifact digest",
            ))?;
        let artifact_sha256 = ArtifactSha256::new(digest)
            .map_err(|_| L1ArtifactLaunchParseError::malformed("invalid artifact digest"))?;
        let identity = args[5]
            .to_str()
            .ok_or(L1ArtifactLaunchParseError::malformed(
                "non-UTF-8 adapter identity",
            ))?;
        let adapter_identity = AdapterIdentity::new(identity)
            .map_err(|_| L1ArtifactLaunchParseError::malformed("invalid adapter identity"))?;
        Ok(Self::new(artifact_path, artifact_sha256, adapter_identity))
    }

    /// The canonical argv values after argv[0].
    #[must_use]
    pub fn runner_args(&self) -> Vec<OsString> {
        vec![
            OsString::from(L1_ARTIFACT_PATH_ARG),
            self.artifact_path.clone().into_os_string(),
            OsString::from(L1_ARTIFACT_SHA256_ARG),
            OsString::from(self.artifact_sha256.as_str()),
            OsString::from(L1_ADAPTER_IDENTITY_ARG),
            OsString::from(self.adapter_identity.as_str()),
        ]
    }

    /// The explicit artifact path handed to the adapter loader.
    #[must_use]
    pub fn artifact_path(&self) -> &Path {
        &self.artifact_path
    }

    /// The host-measured canonical artifact digest.
    #[must_use]
    pub const fn artifact_sha256(&self) -> &ArtifactSha256 {
        &self.artifact_sha256
    }

    /// The artifact identity in the provenance vocabulary.
    #[must_use]
    pub fn artifact_identity(&self) -> PluginArtifactIdentity {
        PluginArtifactIdentity::BinarySha256(self.artifact_sha256.as_str().to_owned())
    }

    /// The adapter identity expected to load this artifact.
    #[must_use]
    pub const fn adapter_identity(&self) -> &AdapterIdentity {
        &self.adapter_identity
    }
}

/// Parse failure for [`L1ArtifactLaunch::parse_runner_args`].
///
/// The runner maps every malformed launch to its usage exit. The reason is
/// diagnostic detail, not a caller-branching vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct L1ArtifactLaunchParseError(&'static str);

impl L1ArtifactLaunchParseError {
    const fn malformed(reason: &'static str) -> Self {
        Self(reason)
    }

    /// Static diagnostic detail for logs.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for L1ArtifactLaunchParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "malformed L1 artifact launch arguments: {}", self.0)
    }
}

impl std::error::Error for L1ArtifactLaunchParseError {}

/// How GUI capability is established for an L1 artifact runner.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum L1GuiCapabilitySource {
    /// The child's exact `Hello.capabilities` bitfield is authoritative. The
    /// launcher neither infers per-plugin GUI support nor promotes a floating
    /// mechanism into a Docked attach.
    ChildHello,
}

/// Fixed protocol facts of the current production generic L1 artifact runner.
///
/// The wire protocol has a strict single-version policy: `wire_version` is the
/// exact version both sides must speak, not a negotiated range. PCM delivery is
/// not selected by the launcher; endpoint attach chooses the explicit contract.
/// This value records that the runner transport supports the legacy default and
/// `l1.frame_indexed_pcm.v1` without allowing either to silently replace the
/// other. GUI capability remains the child-advertised `Hello` bitfield.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct L1RunnerProtocolContract {
    wire_version: u16,
    default_pcm_delivery_contract: L1PcmDeliveryContract,
    frame_indexed_pcm_contract: L1PcmDeliveryContract,
    gui_capability_source: L1GuiCapabilitySource,
}

impl L1RunnerProtocolContract {
    /// The contract implemented by the current workspace runner and host.
    pub const CURRENT: Self = Self {
        wire_version: wire::WIRE_VERSION,
        default_pcm_delivery_contract: L1PcmDeliveryContract::LegacyBlockCount,
        frame_indexed_pcm_contract: L1PcmDeliveryContract::FrameIndexedPcmV1,
        gui_capability_source: L1GuiCapabilitySource::ChildHello,
    };

    /// Exact wire protocol version spoken by this runner generation.
    #[must_use]
    pub const fn wire_version(self) -> u16 {
        self.wire_version
    }

    /// The default endpoint PCM delivery contract.
    #[must_use]
    pub const fn default_pcm_delivery_contract(self) -> L1PcmDeliveryContract {
        self.default_pcm_delivery_contract
    }

    /// The supported frame-indexed PCM contract version.
    #[must_use]
    pub const fn frame_indexed_pcm_contract(self) -> L1PcmDeliveryContract {
        self.frame_indexed_pcm_contract
    }

    /// Where GUI capability is established.
    #[must_use]
    pub const fn gui_capability_source(self) -> L1GuiCapabilitySource {
        self.gui_capability_source
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch() -> L1ArtifactLaunch {
        L1ArtifactLaunch::new(
            "artifact.bin",
            ArtifactSha256::new("a".repeat(64)).unwrap(),
            AdapterIdentity::new("vst3").unwrap(),
        )
    }

    #[test]
    fn runner_args_roundtrip_preserves_the_typed_launch() {
        let launch = launch();
        let parsed = L1ArtifactLaunch::parse_runner_args(launch.runner_args()).unwrap();
        assert_eq!(parsed, launch);
    }

    #[test]
    fn parse_rejects_extra_arguments_fail_closed() {
        let mut args = launch().runner_args();
        args.push(OsString::from("--fallback"));
        assert!(L1ArtifactLaunch::parse_runner_args(args).is_err());
    }

    #[test]
    fn parse_rejects_reordered_flags_fail_closed() {
        let mut args = launch().runner_args();
        args.swap(0, 2);
        assert!(L1ArtifactLaunch::parse_runner_args(args).is_err());
    }

    #[test]
    fn adapter_identity_validation_rejects_non_machine_tokens() {
        assert_eq!(AdapterIdentity::new(""), Err(AdapterIdentityError::Empty));
        assert_eq!(
            AdapterIdentity::new("VST3"),
            Err(AdapterIdentityError::InvalidCharacter)
        );
    }

    #[test]
    fn digest_validation_is_canonical_lowercase_sha256() {
        assert!(ArtifactSha256::new("A".repeat(64)).is_err());
        assert!(ArtifactSha256::new("a".repeat(63)).is_err());
        assert!(ArtifactSha256::new("a".repeat(64)).is_ok());
    }

    #[test]
    fn current_protocol_names_exact_versions_and_gui_source() {
        let protocol = L1RunnerProtocolContract::CURRENT;
        assert_eq!(protocol.wire_version(), wire::WIRE_VERSION);
        assert_eq!(
            protocol.default_pcm_delivery_contract(),
            L1PcmDeliveryContract::LegacyBlockCount
        );
        assert_eq!(
            protocol.frame_indexed_pcm_contract().as_str(),
            wire::L1_FRAME_INDEXED_PCM_V1_CONTRACT
        );
        assert_eq!(
            protocol.gui_capability_source(),
            L1GuiCapabilitySource::ChildHello
        );
    }
}
