//! post-attach parameter snapshot の中立語彙。
//!
//! このモジュールは、host が instance ごとに所有する immutable な
//! parameter snapshot、capability generation、enumeration revision、
//! removal tombstone/lineage、table validation、generation transition を
//! 定義する。plugin-facing の RT event payload には generation を混ぜない。
//! scan 自体や ABI 通知の解釈は host/adapter の責務であり、ここにあるのは
//! non-RT control plane の純粋な判定・遷移語彙だけである。

use std::collections::BTreeSet;
use std::fmt;

use ruviform_media_core::Result as MediaResult;

use crate::control_delivery::ParamQuantization;
use crate::descriptor::sha256_hex;
use crate::param::{
    ParamFlags, ParamId, ParamInfo, ParamValue, denormalize_plain_range_value,
    normalize_plain_range_value,
};

/// 1 つの snapshot が保持できる parameter row 数の上限。
///
/// 上限を超える table は publish しない。legacy [`ParamInfo`] surfaceではなく、
/// post-attach snapshot validation にだけ適用する。
pub const MAX_PARAMETER_SNAPSHOT_ROWS: usize = 4096;

/// instance 寿命内で lineage/tombstone 判定のために保持できる distinct
/// parameter id 数の上限。
///
/// 上限を超える場合は tombstone を黙って捨てず、publication を fail-closed に
/// 拒否する。
pub const MAX_PARAMETER_LINEAGE_IDS: usize = 8192;

/// post-attach snapshot で使用を禁止する reserved/invalid parameter id。
///
/// `u32::MAX` は少なくとも CLAP の `CLAP_INVALID_ID` と衝突し、中立の
/// cross-ABI snapshot では表現できない。したがってこの snapshot 語彙では
/// reserved id として拒否する。legacy [`Plugin::params`](crate::Plugin::params)
/// の静的 surface へ既存 id 規則を変更するものではない。
pub const RESERVED_PARAM_ID: ParamId = ParamId(u32::MAX);

/// instance 単位の capability generation。
///
/// 最初の successful publication は generation 1である。host だけが
/// generation を進め、consumer/plugin は新しい generation を
/// mint しない。tuple field は非公開なので、外部 crate は観測した generationを
/// 比較・保持できるが任意値を作れない。
///
/// **RT contract:** RT-suitable — `Copy` value type。RT event payloadへは
/// 混入させず、control-plane validation metadataとしてだけ使う。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CapabilityGeneration(u64);

impl CapabilityGeneration {
    /// 最初の successful publication に割り当てる generation。
    pub(crate) const INITIAL: Self = Self(1);

    /// generation の数値。
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Reconstructs a generation observed on the wire.
    ///
    /// This is crate-internal so consumers and plugins cannot mint arbitrary
    /// generations. Raw zero is invalid: generation numbering starts at 1.
    pub(crate) const fn from_wire_raw(raw: u64) -> Option<Self> {
        if raw == 0 { None } else { Some(Self(raw)) }
    }

    const fn checked_next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(next) => Some(Self(next)),
            None => None,
        }
    }
}

impl fmt::Display for CapabilityGeneration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// owned parameter snapshot row。
///
/// [`ParamInfo`] と同じ意味論を持つが、name/unit を `String` で所有する。
/// refresh table へ `&'static` 参照や `infos.leak()` を持ち込まないための
/// 型である。`default_value` は plain domain `[min_value, max_value]` の値であり、
/// normalized value ではない。
///
/// **RT contract:** non-RT only — `String`/`Vec` storage を所有する。
#[derive(Clone, Debug, PartialEq)]
pub struct ParamInfoOwned {
    /// parameter identifier。
    pub id: ParamId,
    /// 人間向けの parameter name。
    pub name: String,
    /// Display unit。unit-less の場合は空文字列。
    pub unit: String,
    /// plain value range の下限。
    pub min_value: f64,
    /// plain value range の上限。
    pub max_value: f64,
    /// plain domain の default value。
    pub default_value: f64,
    /// Capability flags。
    pub flags: ParamFlags,
    /// 報告された quantization 則（[`ParamQuantization`] の語彙）。
    /// `None` は「則が報告されなかった」誠実な答えであり、推測で
    /// 埋めない。post-attach snapshot が write 判断の正本なのでこの
    /// row が運ぶ — ABI adapter は scan 時に provider の報告値を写し、
    /// in-process plugin は `enumerate_parameters` の override で宣言
    /// する。静的 [`ParamInfo`] 表はこの field を持たないため
    /// [`From<&ParamInfo>`] fallback 変換は常に `None` を返す
    /// （設計 D4、Issue #318）。
    pub quantization: Option<ParamQuantization>,
}

impl ParamInfoOwned {
    /// plain-domain valueを normalized domain `[0.0, 1.0]` へ写像する。
    /// 変換規則は [`ParamInfo::normalize`] と同一である。
    ///
    /// **RT contract:** RT-suitable — pure math, allocation-free。
    ///
    /// # Errors
    ///
    /// `plain` が NaN または ±inf の場合に
    /// [`ruviform_media_core::Error::InvalidValue`] を返す。
    pub fn normalize(&self, plain: f64) -> MediaResult<ParamValue> {
        normalize_plain_range_value(self.min_value, self.max_value, plain)
    }

    /// normalized valueを plain domain へ写像する。変換規則は
    /// [`ParamInfo::denormalize`] と同一である。
    ///
    /// **RT contract:** RT-suitable — pure math, allocation-free。
    #[must_use]
    #[inline]
    pub fn denormalize(&self, normalized: ParamValue) -> f64 {
        denormalize_plain_range_value(self.min_value, self.max_value, normalized)
    }

    /// plain domainの default valueを normalized domainで返す。
    ///
    /// **RT contract:** RT-suitable — pure math, allocation-free。
    ///
    /// # Errors
    ///
    /// `default_value` が NaN または ±inf の場合に
    /// [`ruviform_media_core::Error::InvalidValue`] を返す。
    pub fn default_normalized(&self) -> MediaResult<ParamValue> {
        self.normalize(self.default_value)
    }
}

impl From<&ParamInfo> for ParamInfoOwned {
    fn from(info: &ParamInfo) -> Self {
        Self {
            id: info.id,
            name: info.name.to_owned(),
            unit: info.unit.to_owned(),
            min_value: info.min_value,
            max_value: info.max_value,
            default_value: info.default_value,
            flags: info.flags,
            quantization: None,
        }
    }
}

impl From<ParamInfo> for ParamInfoOwned {
    fn from(info: ParamInfo) -> Self {
        Self::from(&info)
    }
}

/// capability-relevant fingerprint。
///
/// write routing/write capability に影響する parameter identity/state の
/// deterministic な fingerprintであり、display-only metadata は含まない。
/// 比較と保持だけを公開し、canonical encoding 手順を外部へ公開しない。
///
/// **RT contract:** non-RT only — digest string を保持する。
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CapabilityFingerprint(String);

impl CapabilityFingerprint {
    /// lowercase SHA-256 hex digest。
    ///
    /// **RT contract:** non-RT only — digest string を借用する。
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// parameter table validation の拒否理由。
///
/// この enum は `#[non_exhaustive]` であり、将来の validation 強化で
/// variant を追加できる。
///
/// **RT contract:** RT-suitable — `Copy` value type。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ParameterTableValidationError {
    /// row 数が [`MAX_PARAMETER_SNAPSHOT_ROWS`] を超えた。
    TooManyRows {
        /// 入力 row 数。
        rows: usize,
        /// 許可上限。
        max_rows: usize,
    },
    /// 同じ [`ParamId`] が複数 row に現れた。
    DuplicateParamId {
        /// 重複した id。
        id: ParamId,
    },
    /// reserved/invalid id が使われた。
    ReservedParamId {
        /// 拒否された id。
        id: ParamId,
    },
    /// range の少なくとも一方が NaN または ±inf。
    NonFiniteRange {
        /// 対象 id。
        id: ParamId,
        /// 入力下限。
        min_value: f64,
        /// 入力上限。
        max_value: f64,
    },
    /// `min_value > max_value`。
    InvalidRange {
        /// 対象 id。
        id: ParamId,
        /// 入力下限。
        min_value: f64,
        /// 入力上限。
        max_value: f64,
    },
    /// default value が NaN または ±inf。
    NonFiniteDefault {
        /// 対象 id。
        id: ParamId,
        /// 入力 default。
        default_value: f64,
    },
    /// flags bitmask をこの revision の既知 flag 集合として decode できない。
    UndecodableFlags {
        /// 対象 id。
        id: ParamId,
        /// 拒否された raw bits。
        bits: u32,
    },
}

impl fmt::Display for ParameterTableValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyRows { rows, max_rows } => {
                write!(f, "parameter table has {rows} rows; maximum is {max_rows}")
            }
            Self::DuplicateParamId { id } => write!(f, "duplicate parameter id {}", id.0),
            Self::ReservedParamId { id } => write!(f, "reserved parameter id {}", id.0),
            Self::NonFiniteRange {
                id,
                min_value,
                max_value,
            } => write!(
                f,
                "parameter {} has non-finite range [{min_value}, {max_value}]",
                id.0
            ),
            Self::InvalidRange {
                id,
                min_value,
                max_value,
            } => write!(
                f,
                "parameter {} has invalid range [{min_value}, {max_value}]",
                id.0
            ),
            Self::NonFiniteDefault { id, default_value } => write!(
                f,
                "parameter {} has non-finite default {default_value}",
                id.0
            ),
            Self::UndecodableFlags { id, bits } => {
                write!(f, "parameter {} has undecodable flags 0x{bits:08x}", id.0)
            }
        }
    }
}

impl core::error::Error for ParameterTableValidationError {}

/// post-attach snapshot table の bounded validation。
///
/// 次をすべて満たす tableだけが publication 候補になる。
///
/// - row 数が [`MAX_PARAMETER_SNAPSHOT_ROWS`] 以下。
/// - duplicate [`ParamId`] がない。
/// - [`RESERVED_PARAM_ID`] を使わない。
/// - `min_value <= max_value`。
/// - range/default が finite。
/// - flags が [`ParamFlags::from_bits`] で decode 可能。
///
/// この関数は状態を持たず、入力を publish もしない pure validation である。
///
/// **RT contract:** non-RT only — bounded `O(n log n)` set operationを行う。
///
/// # Errors
///
/// [`ParameterTableValidationError`] の最初に検出した違反を返す。
pub fn validate_parameter_table(
    rows: &[ParamInfoOwned],
) -> Result<(), ParameterTableValidationError> {
    if rows.len() > MAX_PARAMETER_SNAPSHOT_ROWS {
        return Err(ParameterTableValidationError::TooManyRows {
            rows: rows.len(),
            max_rows: MAX_PARAMETER_SNAPSHOT_ROWS,
        });
    }

    let mut seen = BTreeSet::new();
    for row in rows {
        if row.id == RESERVED_PARAM_ID {
            return Err(ParameterTableValidationError::ReservedParamId { id: row.id });
        }
        if !seen.insert(row.id) {
            return Err(ParameterTableValidationError::DuplicateParamId { id: row.id });
        }
        if !row.min_value.is_finite() || !row.max_value.is_finite() {
            return Err(ParameterTableValidationError::NonFiniteRange {
                id: row.id,
                min_value: row.min_value,
                max_value: row.max_value,
            });
        }
        if row.min_value > row.max_value {
            return Err(ParameterTableValidationError::InvalidRange {
                id: row.id,
                min_value: row.min_value,
                max_value: row.max_value,
            });
        }
        if !row.default_value.is_finite() {
            return Err(ParameterTableValidationError::NonFiniteDefault {
                id: row.id,
                default_value: row.default_value,
            });
        }
        if ParamFlags::from_bits(row.flags.bits()).is_none() {
            return Err(ParameterTableValidationError::UndecodableFlags {
                id: row.id,
                bits: row.flags.bits(),
            });
        }
    }
    Ok(())
}

const CAPABILITY_FINGERPRINT_DOMAIN: &[u8] = b"rf1090-param-capability-v2";

fn canonical_f64_bits(value: f64) -> u64 {
    if value.to_bits() == (-0.0f64).to_bits() {
        0.0f64.to_bits()
    } else {
        value.to_bits()
    }
}

fn capability_flag_bits(flags: ParamFlags) -> u32 {
    flags.bits() & !ParamFlags::HIDDEN.bits()
}

/// Canonical per-row quantization encoding for the capability
/// fingerprint: `None` reports no rule, `Continuous` reports the
/// explicit continuous answer, `Stepped` carries its level count and
/// `Enumerated` names the kind — the same distinctions the reported
/// value makes, so a reporting change is a capability change.
fn encode_capability_quantization(quantization: Option<ParamQuantization>, out: &mut Vec<u8>) {
    match quantization {
        None => out.push(0),
        Some(ParamQuantization::Continuous) => out.push(1),
        Some(ParamQuantization::Stepped { steps }) => {
            out.push(2);
            out.extend_from_slice(&steps.to_le_bytes());
        }
        Some(ParamQuantization::Enumerated) => out.push(3),
    }
}

/// capability-relevant fingerprint を計算する。
///
/// fingerprint には parameter id 集合、range、default、write/automation に
/// 関係する flags、報告された quantization 則を含める。`HIDDEN`・name・
/// unit は display-only metadata として除外する。row の列挙順は write
/// routing identity ではないため、
/// id で canonical sort した順序で hash し、同一集合・同一 capability metadata
/// の table は入力順に依存せず同じ fingerprintになる。
///
/// 新規外部依存を避けるため、既存の dependency-free SHA-256 helperへ
/// canonical little-endian encodingを入力する。fingerprintは capability
/// transition の比較用途であり、evidence digestや署名ではない。
///
/// **RT contract:** non-RT only — bounded sort、encoding、digest計算を行う。
#[must_use]
pub fn capability_relevant_fingerprint(rows: &[ParamInfoOwned]) -> CapabilityFingerprint {
    let mut ordered: Vec<&ParamInfoOwned> = rows.iter().collect();
    ordered.sort_by_key(|row| row.id);

    let row_count = u64::try_from(ordered.len()).unwrap_or(u64::MAX);
    let mut encoded = Vec::with_capacity(
        CAPABILITY_FINGERPRINT_DOMAIN.len() + 8 + ordered.len().saturating_mul(37),
    );
    encoded.extend_from_slice(CAPABILITY_FINGERPRINT_DOMAIN);
    encoded.extend_from_slice(&row_count.to_le_bytes());
    for row in ordered {
        encoded.extend_from_slice(&row.id.0.to_le_bytes());
        encoded.extend_from_slice(&canonical_f64_bits(row.min_value).to_le_bytes());
        encoded.extend_from_slice(&canonical_f64_bits(row.max_value).to_le_bytes());
        encoded.extend_from_slice(&canonical_f64_bits(row.default_value).to_le_bytes());
        encoded.extend_from_slice(&capability_flag_bits(row.flags).to_le_bytes());
        encode_capability_quantization(row.quantization, &mut encoded);
    }
    CapabilityFingerprint(sha256_hex(&encoded))
}

/// immutable parameter snapshot。
///
/// row の順序は publication 時の列挙順を保存する。write token が pin するのは
/// [`CapabilityGeneration`] だけであり、enumeration revision は観測順序である。
/// fields は非公開なので、構築後に row や generationを外部から書き換えられない。
///
/// **RT contract:** non-RT only — owned row vector を保持する。
#[derive(Clone, Debug, PartialEq)]
pub struct ParameterSnapshot {
    generation: CapabilityGeneration,
    enumeration_revision: u64,
    params: Vec<ParamInfoOwned>,
}

impl ParameterSnapshot {
    pub(crate) const fn new(
        generation: CapabilityGeneration,
        enumeration_revision: u64,
        params: Vec<ParamInfoOwned>,
    ) -> Self {
        Self {
            generation,
            enumeration_revision,
            params,
        }
    }

    /// この snapshot の capability generation。
    #[must_use]
    pub const fn generation(&self) -> CapabilityGeneration {
        self.generation
    }

    /// successful publication ごとに進む観測 revision。
    #[must_use]
    pub const fn enumeration_revision(&self) -> u64 {
        self.enumeration_revision
    }

    /// publication 時の順序を保つ owned parameter rows。
    #[must_use]
    pub fn params(&self) -> &[ParamInfoOwned] {
        &self.params
    }
}

/// structural invalidation の理由。
///
/// 現行語彙では capability/write routing に影響する構造変化を1つにまとめる。
/// ABI 固有の通知意味論は adapter が解釈し、value-only/display-only notificationを
/// この理由へ昇格させない。
///
/// **RT contract:** RT-suitable — `Copy` value type。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ParameterInvalidationReason {
    /// parameter の追加・削除・id再利用、または range/default/flags 等の
    /// capability-relevant metadata が変化した可能性がある。
    StructuralChange,
}

/// host が公開する parameter enumeration status。
///
/// `Invalidated` は少なくとも1つの prior generation が存在したことを保持する。
/// `Unsupported` は ABI/host layer に仕組みがない確定状態、`Unknown` は
/// capability/evidence 未確立または initial scan 未完了である。
///
/// **RT contract:** non-RT only — `Current` は owned snapshotを保持する。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ParameterEnumerationStatus {
    /// 現在公開中の immutable snapshot。
    Current(ParameterSnapshot),
    /// structural invalidation 後で再列挙未完。stale write を `Unknown` へ
    /// 潰さないため prior generation を保持する。
    Invalidated {
        /// invalidation 時点の最後の published generation。
        last_generation: CapabilityGeneration,
        /// invalidation の分類。
        reason: ParameterInvalidationReason,
    },
    /// dynamic re-enumeration を ABI/host layer が提供しない確定状態。
    Unsupported,
    /// capability/evidence 未確立、または initial scan未完了。
    Unknown,
}

/// parameter id の lineage 分類。
///
/// **RT contract:** RT-suitable — `Copy` value type。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ParameterIdLineage {
    /// 現在 snapshot に存在する id。過去に removal されていても再追加後は
    /// 現在 id として分類する。
    Current,
    /// 過去の generationで enumerate されたが現在 snapshot にはない id。
    /// 同名別 id が存在してもこの分類は変わらない。
    Removed,
    /// この instance で一度も enumerate されていない id。
    NeverEnumerated,
}

/// bounded parameter lineage/tombstone collection。
///
/// `enumerated` は instance 寿命内に観測した distinct id、`current` は現在
/// snapshot の id 集合である。removal tombstone は `enumerated - current`
/// として導出し、id が再追加された場合は tombstoneではなく currentへ戻る。
/// distinct id 数は [`MAX_PARAMETER_LINEAGE_IDS`] で boundedであり、上限超過は
/// publication errorとして扱う。
///
/// **RT contract:** non-RT only — bounded `BTreeSet` storageを保持する。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParameterLineage {
    enumerated: BTreeSet<ParamId>,
    current: BTreeSet<ParamId>,
}

impl ParameterLineage {
    /// 空の lineage。
    ///
    /// **RT contract:** non-RT only — empty set を構築する。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// id の現在 lineage を分類する。
    ///
    /// **RT contract:** non-RT only — bounded set lookup。
    #[must_use]
    pub fn classify(&self, id: ParamId) -> ParameterIdLineage {
        if self.current.contains(&id) {
            ParameterIdLineage::Current
        } else if self.enumerated.contains(&id) {
            ParameterIdLineage::Removed
        } else {
            ParameterIdLineage::NeverEnumerated
        }
    }

    /// removal tombstone となっている id を昇順で返す。
    ///
    /// **RT contract:** non-RT only — bounded iterator。
    pub fn tombstones(&self) -> impl Iterator<Item = ParamId> + '_ {
        self.enumerated.difference(&self.current).copied()
    }

    /// instance 寿命内に観測した distinct id 数。
    #[must_use]
    pub fn enumerated_count(&self) -> usize {
        self.enumerated.len()
    }

    /// 現在 removal tombstone となっている id 数。
    #[must_use]
    pub fn tombstone_count(&self) -> usize {
        self.enumerated.len().saturating_sub(self.current.len())
    }

    fn after_publication(
        &self,
        rows: &[ParamInfoOwned],
    ) -> Result<Self, ParameterPublicationError> {
        let mut enumerated = self.enumerated.clone();
        for row in rows {
            enumerated.insert(row.id);
        }
        if enumerated.len() > MAX_PARAMETER_LINEAGE_IDS {
            return Err(ParameterPublicationError::LineageLimitExceeded {
                required_entries: enumerated.len(),
                max_entries: MAX_PARAMETER_LINEAGE_IDS,
            });
        }
        let current = rows.iter().map(|row| row.id).collect();
        Ok(Self {
            enumerated,
            current,
        })
    }
}

/// scan の完了状態。
///
/// generation transition helperへの入力であり、scan実行そのものは行わない。
/// `Partial` は row が valid に見えても publishしない。`Failed` と `Partial` は
/// state を変えず、`Complete` だけが validation/publication候補になる。
///
/// **RT contract:** non-RT only — owned tableを運ぶ。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum ParameterScanResult {
    /// scan成功で、complete tableを得た。
    Complete(Vec<ParamInfoOwned>),
    /// scanが部分的で、complete tableとして publishできない。payloadは
    /// 観測できた部分であり、generation/fingerprint判定には使わない。
    Partial(Vec<ParamInfoOwned>),
    /// scan失敗。直前の publication stateを変更しない。
    Failed,
}

/// publication が失敗した理由。
///
/// **RT contract:** RT-suitable — `Copy` value type。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ParameterPublicationError {
    /// input tableが validationを通過しなかった。
    InvalidTable(ParameterTableValidationError),
    /// distinct id lineageが bounded上限を超えた。
    LineageLimitExceeded {
        /// publicationが要求した distinct id 数。
        required_entries: usize,
        /// 許可上限。
        max_entries: usize,
    },
    /// capability generation の `u64` incrementが表現できない。silent wrapはしない。
    GenerationExhausted,
    /// enumeration revision の `u64` incrementが表現できない。silent wrapはしない。
    EnumerationRevisionExhausted,
}

impl fmt::Display for ParameterPublicationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTable(error) => write!(f, "invalid parameter table: {error}"),
            Self::LineageLimitExceeded {
                required_entries,
                max_entries,
            } => write!(
                f,
                "parameter lineage requires {required_entries} entries; maximum is {max_entries}"
            ),
            Self::GenerationExhausted => write!(f, "capability generation exhausted"),
            Self::EnumerationRevisionExhausted => {
                write!(f, "parameter enumeration revision exhausted")
            }
        }
    }
}

impl core::error::Error for ParameterPublicationError {}

impl From<ParameterTableValidationError> for ParameterPublicationError {
    fn from(error: ParameterTableValidationError) -> Self {
        Self::InvalidTable(error)
    }
}

/// successful publication の結果。
///
/// **RT contract:** non-RT only — capability fingerprint stringを保持する。
#[derive(Clone, Debug, PartialEq)]
pub struct ParameterPublication {
    generation: CapabilityGeneration,
    enumeration_revision: u64,
    fingerprint: CapabilityFingerprint,
    generation_advanced: bool,
    structural_invalidation_completed: bool,
}

impl ParameterPublication {
    /// publishされた capability generation。
    #[must_use]
    pub const fn generation(&self) -> CapabilityGeneration {
        self.generation
    }

    /// publish後の enumeration revision。
    #[must_use]
    pub const fn enumeration_revision(&self) -> u64 {
        self.enumeration_revision
    }

    /// publishした tableの capability-relevant fingerprint。
    #[must_use]
    pub const fn fingerprint(&self) -> &CapabilityFingerprint {
        &self.fingerprint
    }

    /// capability generationが進んだかどうか。
    #[must_use]
    pub const fn generation_advanced(&self) -> bool {
        self.generation_advanced
    }

    /// pending structural invalidationを完了した publicationかどうか。
    #[must_use]
    pub const fn structural_invalidation_completed(&self) -> bool {
        self.structural_invalidation_completed
    }
}

/// generation/tombstone transition helper。
///
/// scan/query/invalidationの結果を deterministic に publication stateへ写像する
/// non-RT の pure state transitionである。query（[`status`](Self::status)）は状態を
/// 変えず、invalidation受信・failed scan・partial scan・invalid tableでは
/// generationを進めない。capability-relevant fingerprint変更または structural
/// invalidation後の successful publicationだけが generationを進める。
///
/// **RT contract:** non-RT only — owned snapshotと bounded lineageを保持する。
#[derive(Clone, Debug, PartialEq)]
pub struct ParameterGenerationTracker {
    status: ParameterEnumerationStatus,
    generation: Option<CapabilityGeneration>,
    enumeration_revision: u64,
    capability_fingerprint: Option<CapabilityFingerprint>,
    structural_invalidation_pending: bool,
    lineage: ParameterLineage,
}

impl Default for ParameterGenerationTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ParameterGenerationTracker {
    /// initial scan未完了の `Unknown` state。
    ///
    /// **RT contract:** non-RT only — empty stateを構築する。
    #[must_use]
    pub fn new() -> Self {
        Self {
            status: ParameterEnumerationStatus::Unknown,
            generation: None,
            enumeration_revision: 0,
            capability_fingerprint: None,
            structural_invalidation_pending: false,
            lineage: ParameterLineage::new(),
        }
    }

    /// dynamic re-enumerationが `Unsupported` である確定 state。
    ///
    /// **RT contract:** non-RT only — empty stateを構築する。
    #[must_use]
    pub fn unsupported() -> Self {
        Self {
            status: ParameterEnumerationStatus::Unsupported,
            ..Self::new()
        }
    }

    /// 現在の enumeration status。queryは状態を変えない。
    #[must_use]
    pub const fn status(&self) -> &ParameterEnumerationStatus {
        &self.status
    }

    /// 現在までの bounded lineage。
    #[must_use]
    pub const fn lineage(&self) -> &ParameterLineage {
        &self.lineage
    }

    /// structural invalidationが publication待ちかどうか。
    #[must_use]
    pub const fn structural_invalidation_pending(&self) -> bool {
        self.structural_invalidation_pending
    }

    /// structural invalidationを記録する。
    ///
    /// prior generationがある場合は statusを `Invalidated` にする。generationや
    /// revisionはここでは進めない。initial scan未完了または `Unsupported` では
    /// statusは変わらないが、pending flagだけは保持する。
    ///
    /// **RT contract:** non-RT only — control-plane state update。
    pub fn invalidate_structural(&mut self, reason: ParameterInvalidationReason) {
        self.structural_invalidation_pending = true;
        if let Some(last_generation) = self.generation {
            self.status = ParameterEnumerationStatus::Invalidated {
                last_generation,
                reason,
            };
        }
    }

    /// scan結果を適用する。
    ///
    /// `Failed` と `Partial` は publicationせず `Ok(None)` を返す。
    /// `Complete` だけを [`publish`](Self::publish) へ渡す。
    ///
    /// **RT contract:** non-RT only — bounded validationと state transition。
    ///
    /// # Errors
    ///
    /// complete tableが invalid、lineage上限超過、generation/revision overflowの
    /// 場合に [`ParameterPublicationError`] を返し、stateを変更しない。
    pub fn apply_scan(
        &mut self,
        scan: ParameterScanResult,
    ) -> Result<Option<ParameterPublication>, ParameterPublicationError> {
        match scan {
            ParameterScanResult::Complete(rows) => self.publish(rows).map(Some),
            ParameterScanResult::Partial(_) | ParameterScanResult::Failed => Ok(None),
        }
    }

    /// complete scan済み tableを publishする。
    ///
    /// successful publicationごとに enumeration revisionを進める。capability
    /// generationは、initial publication、fingerprint変更、または structural
    /// invalidation後の publicationでのみ進める。display-only refreshでは
    /// revisionだけが進み generationは変わらない。
    ///
    /// エラー時は status、generation、revision、fingerprint、lineageを一切変更しない。
    ///
    /// **RT contract:** non-RT only — allocationと bounded sort/set operationを行う。
    ///
    /// # Errors
    ///
    /// [`ParameterPublicationError`] を返す。`u64` overflowは silent wrapせず
    /// `GenerationExhausted` または `EnumerationRevisionExhausted` で拒否する。
    pub fn publish(
        &mut self,
        rows: Vec<ParamInfoOwned>,
    ) -> Result<ParameterPublication, ParameterPublicationError> {
        validate_parameter_table(&rows).map_err(ParameterPublicationError::InvalidTable)?;

        let fingerprint = capability_relevant_fingerprint(&rows);
        let next_lineage = self.lineage.after_publication(&rows)?;
        let generation_advanced = self.generation.is_none()
            || self.capability_fingerprint.as_ref() != Some(&fingerprint)
            || self.structural_invalidation_pending;
        let generation = match (self.generation, generation_advanced) {
            (None, _) => CapabilityGeneration::INITIAL,
            (Some(current), true) => current
                .checked_next()
                .ok_or(ParameterPublicationError::GenerationExhausted)?,
            (Some(current), false) => current,
        };
        let enumeration_revision = self
            .enumeration_revision
            .checked_add(1)
            .ok_or(ParameterPublicationError::EnumerationRevisionExhausted)?;
        let structural_invalidation_completed = self.structural_invalidation_pending;

        let snapshot = ParameterSnapshot::new(generation, enumeration_revision, rows);
        let publication = ParameterPublication {
            generation,
            enumeration_revision,
            fingerprint: fingerprint.clone(),
            generation_advanced,
            structural_invalidation_completed,
        };

        self.status = ParameterEnumerationStatus::Current(snapshot);
        self.generation = Some(generation);
        self.enumeration_revision = enumeration_revision;
        self.capability_fingerprint = Some(fingerprint);
        self.structural_invalidation_pending = false;
        self.lineage = next_lineage;

        Ok(publication)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u32, name: &str) -> ParamInfoOwned {
        ParamInfoOwned {
            id: ParamId(id),
            name: name.to_owned(),
            unit: String::new(),
            min_value: 0.0,
            max_value: 1.0,
            default_value: 0.0,
            flags: ParamFlags::AUTOMATABLE,
            quantization: None,
        }
    }

    #[test]
    fn owned_row_uses_param_info_mapping_rules() {
        let mut owned = row(1, "gain");
        owned.min_value = -60.0;
        owned.max_value = 12.0;
        owned.default_value = 0.0;
        let normalized = owned.normalize(0.0).unwrap();
        assert_eq!(normalized.get(), 60.0 / 72.0);
        assert_eq!(owned.denormalize(normalized), 0.0);
        assert_eq!(owned.default_normalized().unwrap(), normalized);
        assert!(owned.normalize(f64::NAN).is_err());
    }

    #[test]
    fn validation_rejects_invalid_tables() {
        assert_eq!(
            validate_parameter_table(&[row(u32::MAX, "reserved")]),
            Err(ParameterTableValidationError::ReservedParamId {
                id: ParamId(u32::MAX),
            }),
        );
        assert_eq!(
            validate_parameter_table(&[row(1, "a"), row(1, "b")]),
            Err(ParameterTableValidationError::DuplicateParamId { id: ParamId(1) }),
        );

        let mut reversed = row(2, "range");
        reversed.min_value = 2.0;
        reversed.max_value = 1.0;
        assert_eq!(
            validate_parameter_table(&[reversed]),
            Err(ParameterTableValidationError::InvalidRange {
                id: ParamId(2),
                min_value: 2.0,
                max_value: 1.0,
            }),
        );
    }

    #[test]
    fn fingerprint_is_order_independent_and_display_independent() {
        let a = row(1, "first");
        let mut b = row(2, "second");
        b.unit = "dB".to_owned();
        b.flags = b.flags.union(ParamFlags::HIDDEN);
        let baseline = capability_relevant_fingerprint(&[a.clone(), b.clone()]);
        let reordered = capability_relevant_fingerprint(&[b.clone(), a.clone()]);
        assert_eq!(baseline, reordered);

        let renamed = ParamInfoOwned {
            name: "renamed".to_owned(),
            unit: "Hz".to_owned(),
            ..a
        };
        assert_eq!(baseline, capability_relevant_fingerprint(&[renamed, b]),);
    }

    #[test]
    fn fingerprint_changes_for_capability_metadata() {
        let base = row(1, "p");
        let changed_range = ParamInfoOwned {
            max_value: 2.0,
            ..base.clone()
        };
        let changed_default = ParamInfoOwned {
            default_value: 0.5,
            ..base.clone()
        };
        let changed_flags = ParamInfoOwned {
            flags: ParamFlags::READONLY,
            ..base.clone()
        };
        let changed_quantization = ParamInfoOwned {
            quantization: ParamQuantization::stepped(4),
            ..base.clone()
        };
        let baseline = capability_relevant_fingerprint(&[base]);
        assert_ne!(baseline, capability_relevant_fingerprint(&[changed_range]));
        assert_ne!(
            baseline,
            capability_relevant_fingerprint(&[changed_default])
        );
        assert_ne!(baseline, capability_relevant_fingerprint(&[changed_flags]));
        assert_ne!(
            baseline,
            capability_relevant_fingerprint(&[changed_quantization])
        );
    }

    #[test]
    fn generation_overflow_is_rejected_without_wrapping() {
        let mut tracker = ParameterGenerationTracker::new();
        tracker.publish(vec![row(1, "p")]).unwrap();
        tracker.generation = Some(CapabilityGeneration(u64::MAX));
        let mut changed = row(1, "p");
        changed.max_value = 2.0;
        assert_eq!(
            tracker.publish(vec![changed.clone()]),
            Err(ParameterPublicationError::GenerationExhausted),
        );
        assert_eq!(tracker.generation, Some(CapabilityGeneration(u64::MAX)));

        tracker.generation = Some(CapabilityGeneration::INITIAL);
        tracker.enumeration_revision = u64::MAX;
        assert_eq!(
            tracker.publish(vec![changed]),
            Err(ParameterPublicationError::EnumerationRevisionExhausted),
        );
        assert_eq!(tracker.enumeration_revision, u64::MAX);
    }
}
