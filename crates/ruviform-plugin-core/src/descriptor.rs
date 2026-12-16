//! Standard-neutral plugin description: the [`PluginDescriptor`] value
//! type.
//!
//! A descriptor is static data a plugin ships about itself; it carries
//! no runtime state and no standard-specific identifiers. Adapters map
//! these fields onto each standard's own identification scheme.

/// Standard-neutral plugin description.
///
/// All fields are `&'static` — a descriptor is compile-time data baked
/// into the plugin, not host-allocated state. `id` is the stable,
/// standard-neutral identifier (reverse-DNS style, e.g.
/// `"org.example.gain"`); adapters translate it to whatever each plugin
/// standard uses natively.
///
/// **RT contract:** RT-suitable — `Copy` value type.
///
/// # Examples
///
/// ```
/// use ruviform_plugin_core::PluginDescriptor;
///
/// const GAIN: PluginDescriptor = PluginDescriptor {
///     id: "org.example.gain",
///     name: "Gain",
///     vendor: "Ruviform",
///     version: "1.0.0",
///     features: &["audio-effect", "utility"],
/// };
/// assert_eq!(GAIN.id, "org.example.gain");
/// assert_eq!(GAIN.features.len(), 2);
/// ```
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct PluginDescriptor {
    /// Stable standard-neutral identifier (reverse-DNS style).
    pub id: &'static str,
    /// Human-readable plugin name.
    pub name: &'static str,
    /// Vendor / author name.
    pub vendor: &'static str,
    /// Version string in a standard-neutral form (e.g. `"1.0.0"`).
    pub version: &'static str,
    /// Feature descriptors (category tags such as `"audio-effect"`);
    /// may be empty. Adapters map them to standard-specific categories.
    pub features: &'static [&'static str],
}

/// Borrowed descriptor view for plugins that own dynamic metadata.
///
/// Same fields as [`PluginDescriptor`] but borrowing `&'a str`/`&'a [&'a str]`
/// instead of `'static` — adapters projecting native-owned metadata use this.
/// No `Box::leak` / forged statics: the view never outlives its owner.
///
/// ```
/// use ruviform_plugin_core::PluginDescriptorView;
///
/// let id = String::from("org.example.dyn");
/// let name = String::from("Dyn");
/// let vendor = String::from("Vendor");
/// let version = String::from("2.0.0");
/// let feats = [String::from("video-effect"), String::from("utility")];
/// let fv: Vec<&str> = feats.iter().map(String::as_str).collect();
/// let view = PluginDescriptorView {
///     id: &id, name: &name, vendor: &vendor, version: &version,
///     features: &fv,
/// };
/// assert_eq!(view.id, "org.example.dyn");
/// assert_eq!(view.name, "Dyn");
/// assert_eq!(view.features, &["video-effect", "utility"]);
/// ```
///
/// ```compile_fail
/// use ruviform_plugin_core::{PluginDescriptor, PluginDescriptorView};
/// fn escape() -> PluginDescriptorView<'static> {
///     let owner = PluginDescriptor {
///         id: "org.example.d", name: "D", vendor: "V",
///         version: "1", features: &[],
///     };
///     owner.view()
/// }
/// ```
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct PluginDescriptorView<'a> {
    /// Stable standard-neutral identifier (reverse-DNS style).
    pub id: &'a str,
    /// Human-readable plugin name.
    pub name: &'a str,
    /// Vendor / author name.
    pub vendor: &'a str,
    /// Version string in a standard-neutral form.
    pub version: &'a str,
    /// Feature descriptors (category tags); may be empty.
    pub features: &'a [&'a str],
}

impl PluginDescriptor {
    /// Borrowed view of this static descriptor.
    #[must_use]
    pub fn view(&self) -> PluginDescriptorView<'_> {
        PluginDescriptorView {
            id: self.id,
            name: self.name,
            vendor: self.vendor,
            version: self.version,
            features: self.features,
        }
    }
}

// ---------------------------------------------------------------------------
// Host provenance contract (rf#1071)
// ---------------------------------------------------------------------------

use core::fmt::Write as _;

/// How a provenance value became known to the hosting layer.
///
/// This is a trust-boundary label, not a cryptographic proof:
/// `HostObserved` means host/adapter code directly measured or controlled
/// the fact, `ScanVerified` means scan/load metadata was corroborated by
/// the host handshake, `RegistrationDeclared` means the caller declared it
/// at registration time, and `PluginReported` means plugin code supplied
/// the value without independent host corroboration.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProvenanceAuthority {
    /// Host or adapter implementation code directly observed the fact.
    HostObserved,
    /// The value comes from scan/load metadata that the host checked
    /// through its scan or handshake path. The underlying metadata can
    /// still be plugin-authored; this is not a signature or remote
    /// attestation.
    ScanVerified,
    /// The host caller declared the value at registration time.
    RegistrationDeclared,
    /// Plugin code reported the value and the host did not independently
    /// corroborate it.
    PluginReported,
}

/// One provenance dimension, keeping availability separate from value.
///
/// `Unsupported` means this hosting layer has no defined way to know the
/// dimension. `Unknown` means the layer could know it in principle but the
/// observation is absent or incomplete for this instance. Neither may be
/// read as a match.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProvenanceField<T> {
    /// The dimension is not supported at this layer.
    Unsupported,
    /// The dimension is supported in principle but currently unknown.
    Unknown,
    /// A value plus the trust boundary that produced it.
    Value {
        /// The observed or declared value.
        value: T,
        /// How the hosting layer knows it.
        authority: ProvenanceAuthority,
    },
}

impl<T> ProvenanceField<T> {
    /// Convenience constructor for a host-observed value.
    #[must_use]
    pub const fn host_observed(value: T) -> Self {
        Self::Value {
            value,
            authority: ProvenanceAuthority::HostObserved,
        }
    }

    /// Convenience constructor for a scan/load-corroborated value.
    #[must_use]
    pub const fn scan_verified(value: T) -> Self {
        Self::Value {
            value,
            authority: ProvenanceAuthority::ScanVerified,
        }
    }

    /// Convenience constructor for plugin-reported metadata.
    #[must_use]
    pub const fn plugin_reported(value: T) -> Self {
        Self::Value {
            value,
            authority: ProvenanceAuthority::PluginReported,
        }
    }

    /// Borrowed value, if this dimension carries one.
    #[must_use]
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Value { value, .. } => Some(value),
            _ => None,
        }
    }
}

/// Owned form of [`PluginDescriptor`].
///
/// The public descriptor type is compile-time `&'static` data. Provenance
/// and wire query results must instead own the strings they carry; this
/// type is that owned representation. It never invents `'static` lifetime
/// and therefore cannot be converted back into [`PluginDescriptor`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct OwnedPluginDescriptor {
    /// Stable standard-neutral identifier.
    pub id: String,
    /// Human-readable plugin name.
    pub name: String,
    /// Vendor / author name.
    pub vendor: String,
    /// Version string in a standard-neutral form.
    pub version: String,
    /// Feature descriptors; may be empty.
    pub features: Vec<String>,
}

impl From<PluginDescriptor> for OwnedPluginDescriptor {
    fn from(descriptor: PluginDescriptor) -> Self {
        Self {
            id: descriptor.id.to_owned(),
            name: descriptor.name.to_owned(),
            vendor: descriptor.vendor.to_owned(),
            version: descriptor.version.to_owned(),
            features: descriptor
                .features
                .iter()
                .map(|feature| (*feature).to_owned())
                .collect(),
        }
    }
}

impl OwnedPluginDescriptor {
    /// Field-wise equality against a static [`PluginDescriptor`].
    #[must_use]
    pub fn matches(&self, descriptor: &PluginDescriptor) -> bool {
        self.id == descriptor.id
            && self.name == descriptor.name
            && self.vendor == descriptor.vendor
            && self.version == descriptor.version
            && self.features.len() == descriptor.features.len()
            && self
                .features
                .iter()
                .zip(descriptor.features.iter())
                .all(|(owned, expected)| owned == expected)
    }
}

/// Identity of the plugin artifact that was actually loaded.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PluginArtifactIdentity {
    /// Lowercase SHA-256 hex of the loaded binary artifact.
    BinarySha256(String),
    /// Version/revision identity for artifact forms without a direct
    /// binary hash.
    FixtureVersion(String),
}

impl PluginArtifactIdentity {
    /// The identity string without its variant tag.
    #[must_use]
    pub fn value(&self) -> &str {
        match self {
            Self::BinarySha256(value) | Self::FixtureVersion(value) => value,
        }
    }
}

/// Host placement of one instance.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PluginHostMode {
    /// In-process (L0) hosting.
    InProcess,
    /// Out-of-process child (L1) hosting.
    OutOfProcess,
}

/// Host-local identity of one live instance.
///
/// The token is opaque to callers. It distinguishes two live instances of
/// the same binary inside one host run, including slot reuse through the
/// handle generation, but it is not a cryptographic identity and must not
/// be treated as a capability or secret.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PluginInstanceIdentity {
    /// Opaque host-local instance token.
    pub token: String,
}

/// Adapter/loader provenance a [`crate::PluginFactory`] may report.
///
/// This hook is for adapter implementations that themselves loaded (or
/// definitively know) the plugin artifact. A plugin must not use it as a
/// self-description channel: doing so makes the value plugin-reported, not
/// host-observed, and hosts must not treat it as authoritative evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterLoadProvenance {
    /// Identity of the artifact the adapter loaded, when it could be
    /// measured. `None` means the adapter knows the artifact kind but could
    /// not measure this artifact.
    pub artifact: Option<PluginArtifactIdentity>,
    /// Standard-neutral ABI name owned by the adapter (`"vst3"` or
    /// `"clap"` for the corresponding adapters).
    pub abi: String,
    /// Adapter implementation revision. rf#1071 defines this as the
    /// adapter crate version (`CARGO_PKG_VERSION`), not the caller's git
    /// checkout revision.
    pub adapter_revision: String,
}

/// Instance-scoped provenance returned by the host query surface.
///
/// Every identity dimension stays separate: descriptor metadata, artifact
/// identity, ABI, host placement, adapter revision and instance binding
/// must not be collapsed into one ambiguous identity string. Absent or
/// unsupported dimensions remain explicit and never compare as equal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginProvenance {
    /// Descriptor metadata associated with this instance.
    pub descriptor: ProvenanceField<OwnedPluginDescriptor>,
    /// Identity of the artifact actually loaded for this instance.
    pub artifact: ProvenanceField<PluginArtifactIdentity>,
    /// ABI through which the instance is hosted.
    pub abi: ProvenanceField<String>,
    /// Host placement (in-process or out-of-process).
    pub host_mode: ProvenanceField<PluginHostMode>,
    /// Adapter implementation revision.
    pub adapter_revision: ProvenanceField<String>,
    /// Host-local binding of this query to the instance handle.
    pub instance: ProvenanceField<PluginInstanceIdentity>,
}

impl PluginProvenance {
    /// A fully unsupported result — useful as the defined answer for a
    /// layer that cannot implement any dimension.
    #[must_use]
    pub fn unsupported() -> Self {
        Self {
            descriptor: ProvenanceField::Unsupported,
            artifact: ProvenanceField::Unsupported,
            abi: ProvenanceField::Unsupported,
            host_mode: ProvenanceField::Unsupported,
            adapter_revision: ProvenanceField::Unsupported,
            instance: ProvenanceField::Unsupported,
        }
    }
}

/// Dependency-free lowercase SHA-256 hex digest.
///
/// This helper exists so artifact provenance and the offline-render
/// evidence harness use the same canonical binary digest without adding a
/// production dependency to the plugin boundary crates.
///
/// **RT contract:** non-RT only — allocates the padded input copy.
const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

const SHA256_INITIAL: [u32; 8] = [
    0x6a09_e667_u32,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

/// Lowercase SHA-256 of the supplied bytes.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut state = SHA256_INITIAL;
    let (blocks, tail) = bytes.as_chunks::<64>();
    for block in blocks {
        sha256_compress(&mut state, block);
    }
    sha256_finish(state, tail, bytes.len() as u64)
}

pub(crate) fn sha256_bounded_reader(
    input: impl std::io::Read,
    limit: u64,
) -> std::io::Result<String> {
    use std::io::Read as _;

    let mut input = std::io::BufReader::new(input.take(limit.saturating_add(1)));
    let mut state = SHA256_INITIAL;
    let mut block = [0u8; 64];
    let mut bytes = 0u64;
    loop {
        let mut used = 0;
        while used < block.len() {
            match input.read(&mut block[used..]) {
                Ok(0) => return Ok(sha256_finish(state, &block[..used], bytes)),
                Ok(count) => {
                    used += count;
                    bytes += count as u64;
                    if bytes > limit {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "scan file exceeded the byte limit",
                        ));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        sha256_compress(&mut state, &block);
    }
}

fn sha256_finish(mut state: [u32; 8], tail: &[u8], len: u64) -> String {
    let mut block = [0u8; 64];
    block[..tail.len()].copy_from_slice(tail);
    block[tail.len()] = 0x80;
    if tail.len() >= 56 {
        sha256_compress(&mut state, &block);
        block.fill(0);
    }
    block[56..].copy_from_slice(&len.wrapping_mul(8).to_be_bytes());
    sha256_compress(&mut state, &block);
    let mut out = String::with_capacity(64);
    for word in state {
        write!(out, "{word:08x}").unwrap();
    }
    out
}

#[expect(
    clippy::many_single_char_names,
    reason = "SHA-256 round variables use the specification names"
)]
fn sha256_compress(h: &mut [u32; 8], chunk: &[u8; 64]) {
    let mut w = [0_u32; 64];
    for (i, word) in w.iter_mut().take(16).enumerate() {
        let j = i * 4;
        *word = u32::from_be_bytes([chunk[j], chunk[j + 1], chunk[j + 2], chunk[j + 3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let t1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        hh = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    h[0] = h[0].wrapping_add(a);
    h[1] = h[1].wrapping_add(b);
    h[2] = h[2].wrapping_add(c);
    h[3] = h[3].wrapping_add(d);
    h[4] = h[4].wrapping_add(e);
    h[5] = h[5].wrapping_add(f);
    h[6] = h[6].wrapping_add(g);
    h[7] = h[7].wrapping_add(hh);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_holds_literal_fields() {
        const D: PluginDescriptor = PluginDescriptor {
            id: "org.example.d",
            name: "D",
            vendor: "V",
            version: "0.0.1",
            features: &[],
        };
        let no_features: &[&'static str] = &[];
        assert_eq!(D.features, no_features);
        assert_eq!(D, D);
    }

    #[test]
    fn sha256_hex_uses_canonical_lowercase_digest() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
