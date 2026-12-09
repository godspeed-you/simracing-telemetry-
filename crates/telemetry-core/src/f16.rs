//! IEEE 754 binary16 decoding (no external dependency).

/// Convert IEEE 754 half-precision bits to `f32`. Exact for all inputs,
/// including subnormals, infinities and NaN (payload preserved in the top
/// mantissa bits).
pub fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits >> 15) << 31;
    let exp = u32::from((bits >> 10) & 0x1f);
    let mant = u32::from(bits & 0x3ff);
    let out = match (exp, mant) {
        (0, 0) => sign,
        (0, m) => {
            // Subnormal: value = m * 2^-24. Normalize into f32.
            let shift = m.leading_zeros() - 21; // bring MSB to bit 10
            let m = (m << shift) & 0x3ff;
            let e = 127 - 15 - shift + 1;
            sign | (e << 23) | (m << 13)
        }
        (0x1f, 0) => sign | 0x7f80_0000,
        (0x1f, m) => sign | 0x7f80_0000 | (m << 13) | 0x0040_0000,
        (e, m) => sign | ((e + 127 - 15) << 23) | (m << 13),
    };
    f32::from_bits(out)
}

#[cfg(test)]
mod tests {
    use super::f16_bits_to_f32 as f;

    #[test]
    fn reference_values() {
        assert_eq!(f(0x0000), 0.0);
        assert_eq!(f(0x8000).to_bits(), (-0.0f32).to_bits());
        assert_eq!(f(0x3c00), 1.0);
        assert_eq!(f(0xc000), -2.0);
        assert_eq!(f(0x3555), 0.333_251_95);
        assert_eq!(f(0x7bff), 65504.0);
        assert_eq!(f(0x0400), 6.103_515_6e-5); // smallest normal
        assert_eq!(f(0x0001), 5.960_464_5e-8); // smallest subnormal
        assert_eq!(f(0x03ff), 6.097_555e-5); // largest subnormal
        assert_eq!(f(0x7c00), f32::INFINITY);
        assert_eq!(f(0xfc00), f32::NEG_INFINITY);
        assert!(f(0x7e00).is_nan());
    }

    #[test]
    fn all_finite_values_are_monotonic() {
        let mut prev = f(0);
        for b in 1u16..0x7c00 {
            let v = f(b);
            assert!(v > prev, "bits {b:#x}");
            prev = v;
        }
    }
}
