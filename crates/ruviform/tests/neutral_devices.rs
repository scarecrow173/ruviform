//! No OS imports, no owner-crate imports. Empty enumeration is not an error.
#[cfg(feature = "audio-device-port")]
#[test]
fn audio_without_a_system_host() {
    use ruviform::audio::device::{Device, DeviceEnumerator, DeviceError, DeviceResult};

    struct InputUnavailable;
    impl DeviceEnumerator for InputUnavailable {
        fn output_devices(&self) -> DeviceResult<Vec<Box<dyn Device>>> {
            Ok(Vec::new())
        }
        fn default_output_device(&self) -> DeviceResult<Option<Box<dyn Device>>> {
            Ok(None)
        }
        fn input_devices(&self) -> DeviceResult<Vec<Box<dyn Device>>> {
            Err(DeviceError::DeviceBusy)
        }
        fn default_input_device(&self) -> DeviceResult<Option<Box<dyn Device>>> {
            Err(DeviceError::DeviceBusy)
        }
    }

    let host: &dyn DeviceEnumerator = &InputUnavailable;
    assert!(host.output_devices().unwrap().is_empty());
    assert!(host.default_output_device().unwrap().is_none());
    assert!(matches!(host.input_devices(), Err(DeviceError::DeviceBusy)));
    assert!(matches!(
        host.default_input_device(),
        Err(DeviceError::DeviceBusy)
    ));
}

#[cfg(feature = "midi-device-port")]
#[test]
fn midi_without_a_system_backend() {
    use ruviform::music::midi::{
        DeviceError, DeviceResult, MidiInputEnumerator, MidiInputPort, MidiOutputEnumerator,
        MidiOutputPort,
    };

    struct NoOutputSupport;
    impl MidiInputEnumerator for NoOutputSupport {
        fn input_ports(&self) -> DeviceResult<Vec<Box<dyn MidiInputPort>>> {
            Ok(Vec::new())
        }
    }
    impl MidiOutputEnumerator for NoOutputSupport {
        fn output_ports(&self) -> DeviceResult<Vec<Box<dyn MidiOutputPort>>> {
            Err(DeviceError::Unsupported)
        }
    }

    let input: &dyn MidiInputEnumerator = &NoOutputSupport;
    let output: &dyn MidiOutputEnumerator = &NoOutputSupport;
    assert!(input.input_ports().unwrap().is_empty());
    assert!(matches!(
        output.output_ports(),
        Err(DeviceError::Unsupported)
    ));
}
