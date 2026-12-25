//! Parsing and formatting of times. All times are nanoseconds.

use crate::error::Error;

const NS_PER_SECOND: u64 = 1_000_000_000;

/// Suffixes of [`parse_timestamp`], longer ones before the ones they end with.
const TIMESTAMP_UNITS: [(&str, u64); 7] = [
    ("min", 60 * NS_PER_SECOND),
    ("ms", 1_000_000),
    ("us", 1_000),
    ("ns", 1),
    ("h", 3600 * NS_PER_SECOND),
    ("m", 60 * NS_PER_SECOND),
    ("s", NS_PER_SECOND),
];

/// Time suffixes of [`parse_duration_spec`].
const DURATION_UNITS: [(&str, u64); 4] = [
    ("ms", 1_000_000),
    ("us", 1_000),
    ("ns", 1),
    ("s", NS_PER_SECOND),
];

/// Rate suffixes of [`parse_duration_spec`] with the time that holds `rate` units: an interlaced
/// rate counts fields, and a frame has two of them.
const RATE_UNITS: [(&str, u64); 3] = [
    ("fps", NS_PER_SECOND),
    ("p", NS_PER_SECOND),
    ("i", 2 * NS_PER_SECOND),
];

/// Rounded NTSC rates and the exact rates they stand for.
const NTSC_RATES: [(Ratio, Ratio); 3] = [
    (Ratio::new(23_976, 1000), Ratio::new(24_000, 1001)),
    (Ratio::new(2997, 100), Ratio::new(30_000, 1001)),
    (Ratio::new(5994, 100), Ratio::new(60_000, 1001)),
];

/// A non-negative fraction; the denominator is never 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ratio {
    num: u64,
    den: u64,
}

impl Ratio {
    pub const ONE: Self = Self::new(1, 1);

    const fn new(num: u64, den: u64) -> Self {
        Self { num, den }
    }

    /// Parses a decimal number, or two of them with a slash in between. The result is in lowest
    /// terms.
    pub fn parse(s: &str) -> Option<Self> {
        let (num, den) = s.split_once('/').unwrap_or((s, "1"));
        let (num, den) = (parse_ratio(num)?, parse_ratio(den)?);
        // The divisor swaps its two sides.
        let mut a = u128::from(num.num) * u128::from(den.den);
        let mut b = u128::from(num.den) * u128::from(den.num);
        if b == 0 {
            return None;
        }
        let (num, den) = (a, b);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Some(Self::new(
            u64::try_from(num / a).ok()?,
            u64::try_from(den / a).ok()?,
        ))
    }

    pub fn num(self) -> u64 {
        self.num
    }

    pub fn den(self) -> u64 {
        self.den
    }

    fn equals(self, other: Self) -> bool {
        u128::from(self.num) * u128::from(other.den) == u128::from(other.num) * u128::from(self.den)
    }

    /// `self * factor`, rounded to the nearest integer; `None` when that is too large.
    pub fn times(self, factor: u64) -> Option<u64> {
        let den = u128::from(self.den);
        let product = u128::from(self.num) * u128::from(factor);
        u64::try_from((product + den / 2) / den).ok()
    }
}

/// Parses `[HH:]MM:SS[.n{1,9}]` or `<number><unit>` with the unit `h`, `min`, `m`, `s`, `ms`,
/// `us` or `ns`; the number is a decimal or a fraction `n/d`.
pub fn parse_timestamp(s: &str) -> Result<i64, Error> {
    let ns = if s.contains(':') {
        parse_clock(s)
    } else {
        parse_with_units(s, &TIMESTAMP_UNITS)
    };
    ns.and_then(|ns| i64::try_from(ns).ok())
        .ok_or_else(|| Error::Invalid(format!("invalid timestamp '{s}'")))
}

/// Formats as `HH:MM:SS.nnnnnnnnn`; the hours grow beyond two digits when needed.
pub fn format_timestamp(ns: i64) -> String {
    let sign = if ns < 0 { "-" } else { "" };
    let ns = ns.unsigned_abs();
    let seconds = ns / NS_PER_SECOND;
    format!(
        "{sign}{:02}:{:02}:{:02}.{:09}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        ns % NS_PER_SECOND
    )
}

/// Parses the duration of one frame, given as a time (`40ms`, `1/25s`) or as a rate (`25fps`,
/// `24000/1001p`, `50i`). The rounded rates 23.976, 29.97 and 59.94 mean the exact NTSC rates.
pub fn parse_duration_spec(s: &str) -> Result<u64, Error> {
    parse_with_units(s, &DURATION_UNITS)
        .or_else(|| parse_rate(s))
        .filter(|&ns| ns > 0)
        .ok_or_else(|| Error::Invalid(format!("invalid duration '{s}'")))
}

fn parse_rate(s: &str) -> Option<u64> {
    let (number, ns) = strip_unit(s, &RATE_UNITS)?;
    let mut rate = parse_ratio(number)?;
    for (rounded, exact) in NTSC_RATES {
        if rate.equals(rounded) {
            rate = exact;
        }
    }
    if rate.num == 0 {
        return None;
    }
    Ratio::new(rate.den, rate.num).times(ns)
}

fn parse_with_units(s: &str, units: &[(&str, u64)]) -> Option<u64> {
    let (number, ns) = strip_unit(s, units)?;
    parse_ratio(number)?.times(ns)
}

/// Splits off the first matching suffix and returns its factor.
fn strip_unit<'a>(s: &'a str, units: &[(&str, u64)]) -> Option<(&'a str, u64)> {
    units
        .iter()
        .find_map(|&(unit, factor)| Some((s.strip_suffix(unit)?, factor)))
}

fn parse_clock(s: &str) -> Option<u64> {
    let (clock, fraction) = match s.split_once('.') {
        Some((clock, digits)) => (clock, parse_fraction(digits)?),
        None => (s, 0),
    };
    let (rest, seconds) = clock.rsplit_once(':')?;
    let (hours, minutes) = rest.rsplit_once(':').unwrap_or(("0", rest));
    let minutes = parse_digits(minutes).filter(|&m| m < 60)?;
    let seconds = parse_digits(seconds).filter(|&s| s < 60)?;
    parse_digits(hours)?
        .checked_mul(3600)?
        .checked_add(minutes * 60 + seconds)?
        .checked_mul(NS_PER_SECOND)?
        .checked_add(fraction)
}

/// The nanoseconds of a decimal fraction of a second, given by its 1 to 9 digits.
fn parse_fraction(digits: &str) -> Option<u64> {
    let missing = 9u32.checked_sub(u32::try_from(digits.len()).ok()?)?;
    Some(parse_digits(digits)? * 10u64.pow(missing))
}

fn parse_ratio(s: &str) -> Option<Ratio> {
    if let Some((num, den)) = s.split_once('/') {
        let den = parse_digits(den).filter(|&den| den > 0)?;
        return Some(Ratio::new(parse_digits(num)?, den));
    }
    let Some((whole, fraction)) = s.split_once('.') else {
        return Some(Ratio::new(parse_digits(s)?, 1));
    };
    let den = 10u64.checked_pow(u32::try_from(fraction.len()).ok()?)?;
    let num = parse_digits(whole)?
        .checked_mul(den)?
        .checked_add(parse_digits(fraction)?)?;
    Some(Ratio::new(num, den))
}

/// Digits only: `u64::from_str` alone would also accept a leading `+`.
fn parse_digits(s: &str) -> Option<u64> {
    if s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_accept_the_clock_and_unit_forms() {
        let cases = [
            ("01:02:03.5", 3_723_500_000_000),
            ("02:03", 123_000_000_000),
            ("100:00:00.000000001", 360_000_000_000_001),
            ("1.5h", 5_400_000_000_000),
            ("2min", 120_000_000_000),
            ("2m", 120_000_000_000),
            ("90s", 90_000_000_000),
            ("1001/30000s", 33_366_667),
            ("12ms", 12_000_000),
            ("3us", 3_000),
            ("7ns", 7),
        ];
        for (text, ns) in cases {
            assert_eq!(parse_timestamp(text).unwrap(), ns, "{text}");
        }
    }

    #[test]
    fn malformed_timestamps_are_rejected() {
        let cases = [
            "",
            "12",
            "s",
            ":30",
            "00:60",
            "00:60:00",
            "1:2:3:4",
            "00:00:01.",
            "00:00:01.1234567890",
            "+1s",
            "-1s",
            "1/0s",
            "1.s",
            "1,5s",
            "99999999999h",
            "9999999999999:00:00",
        ];
        for text in cases {
            assert!(parse_timestamp(text).is_err(), "{text}");
        }
    }

    #[test]
    fn timestamps_are_formatted_with_nine_decimals() {
        assert_eq!(format_timestamp(0), "00:00:00.000000000");
        assert_eq!(format_timestamp(3_723_000_000_004), "01:02:03.000000004");
        assert_eq!(format_timestamp(360_000_000_000_000), "100:00:00.000000000");
        assert_eq!(format_timestamp(-1_500_000_000), "-00:00:01.500000000");
    }

    #[test]
    fn duration_specs_accept_times_and_rates() {
        let cases = [
            ("40ms", 40_000_000),
            ("1/25s", 40_000_000),
            ("25fps", 40_000_000),
            ("25p", 40_000_000),
            ("50i", 40_000_000),
            ("24000/1001p", 41_708_333),
            ("23.976fps", 41_708_333),
            ("29.97p", 33_366_667),
            ("59.94i", 33_366_667),
            ("59.940p", 16_683_333),
        ];
        for (text, ns) in cases {
            assert_eq!(parse_duration_spec(text).unwrap(), ns, "{text}");
        }
        for text in ["25", "0fps", "0ms", "fps", "1h", "-25fps"] {
            assert!(parse_duration_spec(text).is_err(), "{text}");
        }
    }
}
