// Decode after the measurement so validation never delays a frame ACK.
pub fn assert_decodable(units: &[bytes::Bytes]) {
    assert!(!units.is_empty(), "empty H.264 stream");
    let mut decoder = openh264::decoder::Decoder::new().unwrap();
    let mut decoded = 0;
    for (index, unit) in units.iter().enumerate() {
        let frame = decoder
            .decode(unit)
            .unwrap_or_else(|err| panic!("H.264 access unit {index}: {err}"));
        decoded += usize::from(frame.is_some());
    }
    decoded += decoder.flush_remaining().unwrap().len();
    assert_eq!(decoded, units.len(), "missing H.264 frames");
}
