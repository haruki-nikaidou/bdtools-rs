//! Random numbers for Matroska UIDs.

/// Where UIDs come from.
#[derive(Debug, Clone)]
pub enum UidSource {
    /// The random source of the operating system.
    Os,
    /// A reproducible sequence (splitmix64); the value is the current state, so the initial
    /// value is the seed.
    Seeded(u64),
}

impl UidSource {
    /// The next 64-bit UID, never 0 (Matroska reserves 0 for "no UID").
    ///
    /// # Panics
    ///
    /// Panics when the operating system has no working random source.
    pub fn next_u64(&mut self) -> u64 {
        loop {
            let value = match self {
                Self::Os => getrandom::u64().expect("the system random source must work"),
                Self::Seeded(state) => splitmix64(state),
            };
            if value != 0 {
                return value;
            }
        }
    }

    /// The next 128-bit UID, never all zero.
    ///
    /// # Panics
    ///
    /// Panics when the operating system has no working random source.
    pub fn next_uid128(&mut self) -> [u8; 16] {
        let mut uid = [0; 16];
        uid[..8].copy_from_slice(&self.next_u64().to_be_bytes());
        uid[8..].copy_from_slice(&self.next_u64().to_be_bytes());
        uid
    }
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_source_follows_the_splitmix64_reference_sequence() {
        let mut uids = UidSource::Seeded(1_234_567);
        assert_eq!(uids.next_u64(), 6_457_827_717_110_365_317);
        assert_eq!(uids.next_u64(), 3_203_168_211_198_807_973);
    }

    #[test]
    fn zero_is_never_returned() {
        // splitmix64 maps the state 0 to the output 0; this seed steps onto it first.
        let seed = 0u64.wrapping_sub(0x9E37_79B9_7F4A_7C15);
        assert_eq!(splitmix64(&mut seed.clone()), 0);
        assert_ne!(UidSource::Seeded(seed).next_u64(), 0);
    }
}
