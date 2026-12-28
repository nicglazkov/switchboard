//! WASAPI shared mix frames to little-endian mono speech samples.
pub(super) fn use_calls(default_id: &str, endpoint: &str, cancellation: bool) -> bool {
    cancellation && !endpoint.is_empty() && default_id.to_ascii_lowercase().contains(&endpoint.to_ascii_lowercase())
}

// The first packet may mark stream startup as a discontinuity.
pub(super) fn usable_packet(started: bool, frames: u32, gap: bool) -> bool {
    frames <= 384_000 && !(started && gap)
}

pub(super) fn subtype(guid: [u8; 16]) -> Option<u16> {
    if guid[2..] != [0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113] {
        return None;
    }
    Some(u16::from_le_bytes([guid[0], guid[1]]))
}

pub(super) struct Converter {
    rate: u32,
    width: usize,
    frame: usize,
    float: bool,
    phase: u32,
    sum: f64,
}

impl Converter {
    pub fn new(rate: u32, channels: u16, bits: u16, tag: u16, align: u16) -> Option<Self> {
        let width = usize::from(bits / 8);
        let frame = width * usize::from(channels);
        if !matches!((tag, bits), (1, 16 | 24 | 32) | (3, 32))
            || !(8_000..=384_000).contains(&rate)
            || !(1..=32).contains(&channels)
            || frame != usize::from(align)
        {
            return None;
        }
        Some(Self { rate, width, frame, float: tag == 3, phase: 0, sum: 0. })
    }

    pub fn convert(&mut self, data: &[u8]) -> Vec<u8> {
        let mut output = Vec::new();
        for frame in data.chunks_exact(self.frame) {
            let mut mono = 0.;
            for sample in frame.chunks_exact(self.width) {
                let mut bytes = [0; 4];
                bytes[4 - self.width..].copy_from_slice(sample);
                mono += if self.float {
                    let x = f32::from_le_bytes(bytes);
                    if x.is_finite() { f64::from(x.clamp(-1., 1.)) } else { 0. }
                } else {
                    f64::from(i32::from_le_bytes(bytes)) / 2147483648.
                };
            }
            mono /= (self.frame / self.width) as f64;
            // Average the overlap with each output interval. Keep fractional
            // frames across packets, including 44.1 kHz and silent buffers.
            let mut left = 16_000;
            while left > 0 {
                let weight = left.min(self.rate - self.phase);
                self.sum += mono * f64::from(weight);
                self.phase += weight;
                left -= weight;
                if self.phase == self.rate {
                    let value = (self.sum * 32768. / f64::from(self.rate)).round() as i16;
                    output.extend_from_slice(&value.to_le_bytes());
                    self.phase = 0;
                    self.sum = 0.;
                }
            }
        }
        output
    }
}

#[test]
fn calls_require_the_same_device_and_an_effect() {
    assert!(use_calls("device#{ABC}", "{abc}", true));
    assert!(!use_calls("device#{ABC}", "{def}", true));
    assert!(!use_calls("device#{ABC}", "", true));
    assert!(!use_calls("device#{ABC}", "{ABC}", false));
}

#[test]
fn downmix_and_clip_without_wrapping() {
    assert_eq!(subtype([3, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]), Some(3));
    assert_eq!(subtype([0; 16]), None);
    let mut c = Converter::new(48000, 2, 32, 3, 8).unwrap();
    let data: Vec<_> = [1f32, 0.].repeat(3).into_iter().flat_map(f32::to_le_bytes).collect();
    assert_eq!(c.convert(&data), 16384i16.to_le_bytes());
    let mut c = Converter::new(16000, 1, 32, 3, 4).unwrap();
    assert_eq!(c.convert(&f32::NAN.to_le_bytes()), [0, 0]);
    assert_eq!(c.convert(&2f32.to_le_bytes()), i16::MAX.to_le_bytes());
    for bits in [16, 24, 32] {
        let mut c = Converter::new(16000, 1, bits, 1, bits / 8).unwrap();
        assert_eq!(c.convert(&[0, 0, 0, 128][4 - usize::from(bits / 8)..]), [0, 128]);
    }
    assert!(Converter::new(48000, 2, 32, 3, 4).is_none());
    assert!(Converter::new(0, 0, 8, 1, 0).is_none());
}

#[test]
fn packet_boundaries_do_not_change_the_rate() {
    let mut c = Converter::new(44100, 1, 16, 1, 2).unwrap();
    let data = [0, 64].repeat(441);
    let out: Vec<_> = data.chunks(14).flat_map(|packet| c.convert(packet)).collect();
    assert_eq!(out, [0, 64].repeat(160));
    let mut c = Converter::new(8000, 1, 16, 1, 2).unwrap();
    assert_eq!(c.convert(&[0, 128]), [0, 128, 0, 128]);
}

#[test]
fn gaps_must_not_splice_two_pieces_of_speech() {
    assert!(usable_packet(false, 480, true));
    assert!(!usable_packet(true, 480, true));
    assert!(!usable_packet(true, 0, true));
    assert!(!usable_packet(false, 384_001, false));
    for bits in [24, 32] {
        let mut c = Converter::new(32000, 2, bits, 1, bits / 4).unwrap();
        let mut frame = vec![0; usize::from(bits / 4)];
        frame[usize::from(bits / 8) - 1] = 128;
        assert!(c.convert(&frame).is_empty());
        assert!(c.convert(&[]).is_empty());
        frame.rotate_left(usize::from(bits / 8));
        assert_eq!(c.convert(&frame), (-16384i16).to_le_bytes());
    }
}
