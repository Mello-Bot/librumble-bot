//! Linear gain applied to playback samples.

/// A linear gain factor: finite and not negative. 1.0 leaves the signal unchanged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gain(f32);

impl Gain {
    /// No change.
    pub const UNITY: Self = Self(1.0);

    /// Silence.
    pub const SILENT: Self = Self(0.0);

    /// A gain of `factor`, `None` when it is negative, infinite or NaN.
    pub fn new(factor: f32) -> Option<Self> {
        (factor.is_finite() && factor >= 0.0).then_some(Self(factor))
    }

    /// The linear factor.
    pub fn get(self) -> f32 {
        self.0
    }

    /// Multiplies every sample by the gain, saturating at the `i16` range (the semantics of Python's
    /// `audioop.mul`, which the Mello backend used: the product is floored, then clamped).
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the product is clamped to the i16 range first"
    )]
    #[allow(dead_code, reason = "called by the playback source task of a later task")]
    pub(crate) fn apply(self, samples: &mut [i16]) {
        if self == Self::UNITY {
            return;
        }
        if self == Self::SILENT {
            samples.fill(0);
            return;
        }
        let factor = f64::from(self.0);
        for sample in samples {
            let product = f64::from(*sample) * factor;
            // `audioop` maps everything below -32767 to -32768 and everything above 32767 to 32767.
            *sample = if product >= f64::from(i16::MAX) {
                i16::MAX
            } else if product <= f64::from(i16::MIN) + 1.0 {
                i16::MIN
            } else {
                product.floor() as i16
            };
        }
    }
}

impl Default for Gain {
    fn default() -> Self {
        Self::UNITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn applied(gain: f32, samples: &[i16]) -> Vec<i16> {
        let mut out = samples.to_vec();
        Gain::new(gain).unwrap().apply(&mut out);
        out
    }

    #[test]
    fn new_accepts_only_finite_non_negative_factors() {
        assert_eq!(Gain::new(0.0), Some(Gain::SILENT));
        assert_eq!(Gain::new(1.0), Some(Gain::UNITY));
        assert_eq!(Gain::new(3.5).map(Gain::get), Some(3.5));
        assert_eq!(Gain::new(-0.1), None);
        assert_eq!(Gain::new(f32::NAN), None);
        assert_eq!(Gain::new(f32::INFINITY), None);
        assert_eq!(Gain::new(f32::NEG_INFINITY), None);
        assert_eq!(Gain::default(), Gain::UNITY);
    }

    #[test]
    fn unity_and_silent_are_exact() {
        let samples = [i16::MIN, -1, 0, 1, i16::MAX];
        assert_eq!(applied(1.0, &samples), samples);
        assert_eq!(applied(0.0, &samples), [0; 5]);
    }

    #[test]
    fn gain_scales_and_floors() {
        assert_eq!(applied(0.5, &[100, -100, 101, -101, 1, -1]), [50, -50, 50, -51, 0, -1]);
        assert_eq!(applied(2.0, &[1000, -1000]), [2000, -2000]);
    }

    #[test]
    fn gain_saturates() {
        assert_eq!(
            applied(2.0, &[20_000, -20_000, 16_383, -16_384]),
            [i16::MAX, i16::MIN, 32_766, -32_768]
        );
        assert_eq!(
            applied(1000.0, &[i16::MAX, i16::MIN, 1, -1]),
            [i16::MAX, i16::MIN, 1000, -1000]
        );
        assert_eq!(applied(f32::MAX, &[1, -1, 0]), [i16::MAX, i16::MIN, 0]);
    }

    #[test]
    fn gain_never_overflows_on_any_input() {
        let all: Vec<i16> = (i16::MIN..=i16::MAX).collect();
        for factor in [0.001, 0.3, 0.99, 1.01, 1.7, 4.0, 100.0] {
            let out = applied(factor, &all);
            assert_eq!(out.len(), all.len());
            // The result is monotonic in the input.
            assert!(out.windows(2).all(|w| w[0] <= w[1]), "factor {factor} is not monotonic");
        }
    }

    #[test]
    fn empty_input_is_fine() {
        assert!(applied(2.0, &[]).is_empty());
    }
}
