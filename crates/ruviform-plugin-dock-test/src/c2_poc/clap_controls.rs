//! Independent CLAP controls, not the VST3 thresholds or a C5 admission.
use ruviform_plugin_core::PluginDescriptor;
pub(crate) const ID: &str = "org.ruviform-test.clap-test-editor";
pub(crate) const INITIAL: &[u8] = b"RCE1\x00\x00\x00\x00\xff\xff\xff\xff";
pub(crate) const MARKED: &[u8] = b"RCE1\x10\x32\x54\x76\xef\xcd\xab\x89";

pub(crate) fn editor(descriptors: &[PluginDescriptor]) -> Option<PluginDescriptor> {
    let candidate = crate::dock_routing::unique(descriptors.iter().filter(|d| d.id == ID))?;
    (candidate.name == "test_editor").then_some(*candidate)
}

pub(crate) fn blue(r: i32, g: i32, b: i32) -> bool {
    b > 150 && b > r + 60 && b > g + 60
}

pub(crate) fn state_matches(bytes: &[u8], title: &str, marked: bool) -> bool {
    if marked {
        bytes == MARKED && title == "rvf-test-editor-attach-2|s:76543210"
    } else {
        bytes == INITIAL && title == "rvf-test-editor-attach-2"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c5_requires_a_unique_clap_editor_not_a_similarly_named_vst3() {
        let actual = PluginDescriptor {
            id: ID,
            name: "test_editor",
            vendor: "Ruviform Test",
            version: "0.0.0",
            features: &["audio-effect", "stereo"],
        };
        let wrong = PluginDescriptor {
            id: "org.ruviform-test.vst3-test-editor",
            ..actual
        };
        assert!(editor(&[]).is_none());
        assert!(editor(&[wrong]).is_none());
        assert!(
            editor(&[PluginDescriptor {
                name: "test_stateful",
                ..actual
            }])
            .is_none()
        );
        assert!(editor(&[actual, actual]).is_none());
        assert_eq!(editor(&[wrong, actual]).map(|d| d.id), Some(ID));
    }

    #[test]
    fn c5_rejects_stale_or_mismatched_state_and_wrong_color() {
        let marked = "rvf-test-editor-attach-2|s:76543210";
        let clean = "rvf-test-editor-attach-2";
        assert!(state_matches(MARKED, marked, true));
        assert!(state_matches(INITIAL, clean, false));
        assert!(!state_matches(INITIAL, marked, true));
        assert!(!state_matches(MARKED, clean, false));
        assert!(!state_matches(
            MARKED,
            "rvf-test-editor-attach-1|s:76543210",
            true
        ));
        assert!(!state_matches(
            INITIAL,
            "rvf-test-editor-attach-2|f:1",
            false
        ));
        assert!(blue(0, 0, 255));
        assert!(!blue(0, 255, 0));
        assert!(!blue(255, 255, 255));
        assert!(!blue(40, 52, 48));
    }
}
