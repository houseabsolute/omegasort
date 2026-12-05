use crate::gitignore::GitignorePattern;
use anyhow::Result;
use chrono::{DateTime, NaiveTime, Utc};
use icu_collator::Collator;
use ipnet::IpNet;
use lazy_regex::regex;
use log::debug;
use std::cmp::Ordering;
use std::net::IpAddr;
use typed_path::{
    Utf8Component, Utf8Encoding, Utf8Path, Utf8UnixPath, Utf8WindowsComponent, Utf8WindowsPath,
};

pub(crate) trait Comparer {
    fn is_ordered(&self, str1: &str, str2: &str, reverse: bool) -> Result<bool> {
        let ord = self.cmp_lines(str1, str2)?;
        Ok(if reverse { ord.is_ge() } else { ord.is_le() })
    }

    /// Compares two lines with `cmp`, then breaks a tie between lines that are not the same text by
    /// comparing their bytes. Sorting and `--check` both go through this.
    ///
    /// Without the tiebreak, lines that `cmp` calls equal, like `foo` and `Foo` when sorting
    /// case-insensitively, stay in whatever order the file had them. Then the output depends on the
    /// input order, and two copies of a line can end up with a different line between them, where
    /// `--unique` cannot see that they are copies.
    fn cmp_lines(&self, str1: &str, str2: &str) -> Result<Ordering> {
        Ok(self.cmp(str1, str2)?.then_with(|| str1.cmp(str2)))
    }

    fn cmp(&self, str1: &str, str2: &str) -> Result<Ordering>;
}

pub(crate) struct TextComparer {
    collator: Option<Collator>,
    case_insensitive: bool,
}

impl Comparer for TextComparer {
    fn cmp(&self, str1: &str, str2: &str) -> Result<Ordering> {
        Ok(compare_two_strings(
            self.collator.as_ref(),
            self.case_insensitive,
            str1,
            str2,
        ))
    }
}

impl TextComparer {
    pub(crate) fn new(collator: Option<Collator>, case_insensitive: bool) -> Self {
        Self {
            collator,
            case_insensitive,
        }
    }
}

pub(crate) struct NumberedTextComparer {
    collator: Option<Collator>,
    case_insensitive: bool,
}

impl Comparer for NumberedTextComparer {
    fn cmp(&self, str1: &str, str2: &str) -> Result<Ordering> {
        debug!("NumberedTextComparer comparing `{str1}` <=> `{str2}`");
        let numbered_text_re = regex!(
            r#"(?x)
            \A
            (?P<number>
                [0-9]+
                (?:\.[0-9]+)?
            )?
            (?P<rest>.*)
            \z
        "#
        );

        // This regex will always match since it matches even an empty string.
        let caps1 = numbered_text_re.captures(str1).unwrap();
        let caps2 = numbered_text_re.captures(str2).unwrap();

        // This always has to be at least an empty string.
        let rest1 = caps1.name("rest").unwrap();
        let rest2 = caps2.name("rest").unwrap();

        match (caps1.name("number"), caps2.name("number")) {
            (Some(num1), Some(num2)) => {
                let num1 = num1.as_str();
                let num2 = num2.as_str();

                debug!("  Both strings match the number regex: `{num1}` <=> `{num2}`");
                let ord = compare_decimals(num1, num2);
                if ord != Ordering::Equal {
                    return Ok(ord);
                }
                // The same number can be written more than one way, like `1` and `1.0`.
                debug!("  The numbers have the same value so the comparison will look at the rest of each string");
                Ok(compare_two_strings(
                    self.collator.as_ref(),
                    self.case_insensitive,
                    rest1.as_str(),
                    rest2.as_str(),
                ))
            }
            (Some(_), None) => {
                debug!("  Only the left side matches the number regex ");
                Ok(Ordering::Less)
            }
            (None, Some(_)) => {
                debug!("  Only the right side matches the number regex ");
                Ok(Ordering::Greater)
            }
            (None, None) => {
                debug!("  Neither side matches the number regex, comparing the values as strings");
                Ok(compare_two_strings(
                    self.collator.as_ref(),
                    self.case_insensitive,
                    str1,
                    str2,
                ))
            }
        }
    }
}

impl NumberedTextComparer {
    pub(crate) fn new(collator: Option<Collator>, case_insensitive: bool) -> Self {
        Self {
            collator,
            case_insensitive,
        }
    }
}

pub(crate) struct DatetimeTextComparer {
    collator: Option<Collator>,
    case_insensitive: bool,
}

impl Comparer for DatetimeTextComparer {
    fn cmp(&self, str1: &str, str2: &str) -> Result<Ordering> {
        debug!("DatetimeTextComparer comparing `{str1}` <=> `{str2}`");

        let dt1 = Self::datetime_from_str(str1);
        let dt2 = Self::datetime_from_str(str2);

        match (dt1, dt2) {
            (Some((dt1, rest1)), Some((dt2, rest2))) => {
                debug!("Both strings start with a valid datetime: `{dt1}` <=> `{dt2}`");
                let ord = dt1.cmp(&dt2);
                if ord != Ordering::Equal {
                    return Ok(ord);
                }
                debug!("  The datetimes are equal so the comparison will look at the rest of each string");
                Ok(compare_two_strings(
                    self.collator.as_ref(),
                    self.case_insensitive,
                    rest1,
                    rest2,
                ))
            }
            (Some(_), None) => {
                debug!("  Only the left side has a valid datetime ");
                Ok(Ordering::Less)
            }
            (None, Some(_)) => {
                debug!("  Only the right side has a valid datetime ");
                Ok(Ordering::Greater)
            }
            (None, None) => {
                debug!("  Neither side has a valid datetime, comparing the values as strings");
                Ok(compare_two_strings(
                    self.collator.as_ref(),
                    self.case_insensitive,
                    str1,
                    str2,
                ))
            }
        }
    }
}

impl DatetimeTextComparer {
    pub(crate) fn new(collator: Option<Collator>, case_insensitive: bool) -> Self {
        Self {
            collator,
            case_insensitive,
        }
    }

    /// Returns the datetime a line starts with and the text after it, or `None` if the line does
    /// not start with a datetime.
    ///
    /// A date with no time zone is taken as UTC and a date with no time as midnight. Left to itself
    /// the parser uses the local time zone and the current time of day, which makes the order
    /// depend on the machine and on the moment each line is parsed, so two copies of one date would
    /// not even compare as equal.
    fn datetime_from_str(str: &str) -> Option<(DateTime<Utc>, &str)> {
        let datetime_text_re = regex!(
            r#"(?x)
            \A
            (?P<datetime>\d\S+)
            (?:\s+(?P<rest>.*))?
            \z
        "#
        );
        // The parser fills in today's date for a time with no date, and today's day for a year
        // and month with no day. There is no option to turn that off, so we skip those formats
        // here. Otherwise the order could change from one day to the next.
        let partial_date_re = regex!(
            r#"(?x)
            \A
            (?:
                \d{1,2}:\d{2}
            |
                \d{4}\D\d{1,2}\z
            )
        "#
        );
        let caps = datetime_text_re.captures(str)?;
        let dt_text = caps.name("datetime")?.as_str();
        if partial_date_re.is_match(dt_text) {
            return None;
        }
        let rest = caps.name("rest").map_or("", |r| r.as_str());
        dateparser::parse_with(dt_text, &Utc, NaiveTime::MIN)
            .ok()
            .map(|dt| (dt, rest))
    }
}

/// Compares two numbers that are each written as digits, optionally followed by a `.` and more
/// digits.
///
/// This compares the digits and never turns them into a float. Two different numbers can round to
/// the same `f64`, like `9007199254740992` and `9007199254740993`. They would then count as the
/// same number and be sorted by the text after them, which can put the larger one first.
fn compare_decimals(num1: &str, num2: &str) -> Ordering {
    let (int1, frac1) = decimal_parts(num1);
    let (int2, frac2) = decimal_parts(num2);
    // With the leading zeros gone, the integer with more digits is the larger one, and two with the
    // same number of digits compare the same way as text and as numbers. With the trailing zeros
    // gone, the same is true of two fractions whatever their lengths.
    int1.len()
        .cmp(&int2.len())
        .then_with(|| int1.cmp(int2))
        .then_with(|| frac1.cmp(frac2))
}

/// Splits a number into the digits before and after its `.`, without the leading zeros of the
/// first part or the trailing zeros of the second. Those zeros do not change the number's value.
fn decimal_parts(num: &str) -> (&str, &str) {
    let (int, frac) = num.split_once('.').unwrap_or((num, ""));
    (int.trim_start_matches('0'), frac.trim_end_matches('0'))
}

#[derive(PartialEq)]
pub(crate) enum PathType {
    Unix,
    Windows,
}

pub(crate) struct PathComparer {
    collator: Option<Collator>,
    case_insensitive: bool,
    path_type: PathType,
}

impl Comparer for PathComparer {
    fn cmp(&self, str1: &str, str2: &str) -> Result<Ordering> {
        Ok(match self.path_type {
            PathType::Unix => self.cmp_unix(str1, str2),
            PathType::Windows => self.cmp_windows(str1, str2),
        })
    }
}

impl PathComparer {
    pub(crate) fn new(
        collator: Option<Collator>,
        case_insensitive: bool,
        path_type: PathType,
    ) -> Self {
        Self {
            collator,
            case_insensitive,
            path_type,
        }
    }

    fn cmp_unix(&self, str1: &str, str2: &str) -> Ordering {
        debug!("PathComparer comparing paths as Unix paths: `{str1}` <=> `{str2}`");

        let path1 = Utf8UnixPath::new(str1);
        let path2 = Utf8UnixPath::new(str2);

        if let Some(o) = Self::cmp_absolute(path1, path2) {
            return o;
        }

        self.cmp_components(path1, path2)
    }

    fn cmp_windows(&self, str1: &str, str2: &str) -> Ordering {
        debug!("PathComparer comparing paths as Windows paths: `{str1}` <=> `{str2}`");

        let path1 = Utf8WindowsPath::new(str1);
        let path2 = Utf8WindowsPath::new(str2);

        if let Some(o) = Self::cmp_absolute(path1, path2) {
            return o;
        }

        // We end up calling `components()` again in `cmp_components` but when
        // trying to avoid this by passing the components to `cmp_components`
        // instead of the paths I walked into generic type hell and gave up.
        let path1_first = path1.components().next();
        let path2_first = path2.components().next();

        match (path1_first, path2_first) {
            (
                Some(Utf8WindowsComponent::Prefix(pre1)),
                Some(Utf8WindowsComponent::Prefix(pre2)),
            ) => {
                debug!(
                    "  both sides start with a Windows prefix, comparing `{}` <=> `{}`",
                    pre1.as_str(),
                    pre2.as_str(),
                );
                if pre1 != pre2 {
                    return pre1.cmp(&pre2);
                }
            }
            (Some(Utf8WindowsComponent::Prefix(_)), _) => {
                debug!("  only the left side starts with a Windows prefix");
                return Ordering::Less;
            }
            (_, Some(Utf8WindowsComponent::Prefix(_))) => {
                debug!("  only the right side starts with a Windows prefix");
                return Ordering::Greater;
            }
            _ => {
                debug!("  neither side starts with a Windows prefix");
            }
        }

        self.cmp_components(path1, path2)
    }

    fn cmp_absolute<T>(path1: &Utf8Path<T>, path2: &Utf8Path<T>) -> Option<Ordering>
    where
        T: Utf8Encoding,
    {
        let path1_is_abs = path1.is_absolute();
        let path2_is_abs = path2.is_absolute();

        debug!("  left side is absolute? {path1_is_abs}");
        debug!("  right side is absolute? {path2_is_abs}");

        match (path1_is_abs, path2_is_abs) {
            (true, false) => Some(Ordering::Less),
            (false, true) => Some(Ordering::Greater),
            _ => None,
        }
    }

    fn cmp_components<T>(&self, path1: &Utf8Path<T>, path2: &Utf8Path<T>) -> Ordering
    where
        T: Utf8Encoding,
    {
        let elems1 = path1.components().collect::<Vec<_>>();
        let elems2 = path2.components().collect::<Vec<_>>();

        debug!("  left side has {} components", elems1.len());
        debug!("  right side has {} components", elems2.len());

        match (elems1.is_empty(), elems2.is_empty()) {
            (true, true) => {
                debug!("  neither side has components");
                return Ordering::Equal;
            }
            (true, false) => {
                debug!("  only the left side has components");
                return Ordering::Less;
            }
            (false, true) => {
                debug!("  only the right side has components");
                return Ordering::Greater;
            }
            _ => (),
        }

        if elems1.len() != elems2.len() {
            debug!(
                "  the sides differ in numbers of elements: {} <=> {}",
                elems1.len(),
                elems2.len(),
            );
            return elems1.len().cmp(&elems2.len());
        }

        debug!("  comparing each component in turn");
        for i in 0..elems1.len() {
            let elem1_str = elems1[i].as_str();
            let elem2_str = elems2[i].as_str();
            let ord = compare_two_strings(
                self.collator.as_ref(),
                self.case_insensitive,
                elem1_str,
                elem2_str,
            );
            debug!("  {i}: `{elem1_str}` <=> `{elem2_str}`: {ord:?}");
            if ord != Ordering::Equal {
                return ord;
            }
        }

        debug!("  no differences in path found");
        Ordering::Equal
    }
}

pub(crate) struct GitignoreComparer {
    text_comparer: TextComparer,
}

impl Comparer for GitignoreComparer {
    fn cmp(&self, str1: &str, str2: &str) -> Result<Ordering> {
        debug!("GitignoreComparer comparing patterns: `{str1}` <=> `{str2}`");

        let pat1 = GitignorePattern::new(str1);
        let pat2 = GitignorePattern::new(str2);

        let ord = self.text_comparer.cmp(pat1.path, pat2.path)?;
        debug!("  `{}` <=> `{}`: {ord:?}", pat1.path, pat2.path);
        if ord != Ordering::Equal {
            return Ok(ord);
        }

        // Anchored patterns sort before unanchored ones.
        if pat1.anchored != pat2.anchored {
            debug!("  only one side is anchored, so it sorts first");
            return Ok(pat2.anchored.cmp(&pat1.anchored));
        }

        // Directory-only patterns sort before ones that match any entry.
        if pat1.dir_only != pat2.dir_only {
            debug!("  only one side is directory-only, so it sorts first");
            return Ok(pat2.dir_only.cmp(&pat1.dir_only));
        }

        // `foo` and `**/foo` are the same pattern, so they sort together with the shorter spelling
        // first.
        if pat1.double_star != pat2.double_star {
            debug!("  only one side is spelled with a `**/` prefix, so it sorts last");
            return Ok(pat1.double_star.cmp(&pat2.double_star));
        }

        // Two lines of different polarity are never in the same group, so this never decides
        // anything real. It is here so that the ordering is total.
        if pat1.negated != pat2.negated {
            debug!("  the patterns differ only in whether they are negated");
            return Ok(pat1.negated.cmp(&pat2.negated));
        }

        // Falling back to the bytes means the comparer alone decides the order, rather than leaving
        // it to whether the sort is stable.
        debug!("  falling back to comparing the lines as written");
        Ok(str1.cmp(str2))
    }
}

impl GitignoreComparer {
    pub(crate) fn new(collator: Option<Collator>, case_insensitive: bool) -> Self {
        Self {
            // Gitignore patterns are a flat list of match rules rather than a directory listing, so
            // they are compared as plain text. Sorting them by depth the way `PathComparer` does
            // would put `zzz` above `a/a`, which reads as an error in a file like this.
            text_comparer: TextComparer::new(collator, case_insensitive),
        }
    }
}

pub(crate) struct IpComparer;

impl Comparer for IpComparer {
    fn cmp(&self, str1: &str, str2: &str) -> Result<Ordering> {
        let ip1 = Self::parse_ip_address(str1)?;
        let ip2 = Self::parse_ip_address(str2)?;
        Ok(compare_two_ip_addresses(ip1, ip2))
    }
}

impl IpComparer {
    pub(crate) fn new() -> Self {
        Self
    }

    fn parse_ip_address(addr: &str) -> Result<IpAddr> {
        // We let the parser work out which kind of address this is. Guessing from the text goes
        // wrong for an IPv4-mapped IPv6 address like `::ffff:1.2.3.4`, which has a `.` in it.
        Ok(addr.parse::<IpAddr>()?)
    }
}

pub(crate) struct NetworkComparer;

impl Comparer for NetworkComparer {
    fn cmp(&self, str1: &str, str2: &str) -> Result<Ordering> {
        let net1 = Self::parse_network(str1)?;
        let net2 = Self::parse_network(str2)?;

        let cmp = compare_two_ip_addresses(net1.addr(), net2.addr());
        if cmp != Ordering::Equal {
            return Ok(cmp);
        }

        Ok(net1.prefix_len().cmp(&net2.prefix_len()))
    }
}

impl NetworkComparer {
    pub(crate) fn new() -> Self {
        Self
    }
    fn parse_network(addr: &str) -> Result<IpNet> {
        Ok(addr.parse::<IpNet>()?)
    }
}

fn compare_two_strings(
    collator: Option<&Collator>,
    case_insensitive: bool,
    str1: &str,
    str2: &str,
) -> Ordering {
    if let Some(c) = collator {
        let ord = c.as_borrowed().compare(str1, str2);
        if ord != Ordering::Equal {
            return ord;
        }
        // If the strings are equal according to the collator they may still
        // be different, in which case we want to further sort them
        // somehow. Otherwise they end up sorted based on their original order
        // in the file, which is random and means two files containing the
        // same lines in different order could be sorted differently.
        str1.cmp(str2)
    } else if case_insensitive {
        str1.to_lowercase().cmp(&str2.to_lowercase())
    } else {
        str1.cmp(str2)
    }
}

fn compare_two_ip_addresses(ip1: IpAddr, ip2: IpAddr) -> Ordering {
    match (ip1, ip2) {
        (IpAddr::V4(_), IpAddr::V6(_)) => return Ordering::Less,
        (IpAddr::V6(_), IpAddr::V4(_)) => return Ordering::Greater,
        _ => (),
    }

    let octets1 = octets_for_ip_address(ip1);
    let octets2 = octets_for_ip_address(ip2);

    for i in 0..octets1.len() {
        if octets1[i] != octets2[i] {
            return octets1[i].cmp(&octets2[i]);
        }
    }

    Ordering::Equal
}

fn octets_for_ip_address(ip: IpAddr) -> [u8; 16] {
    match ip {
        IpAddr::V4(ip) => ip.to_ipv6_compatible().octets(),
        IpAddr::V6(ip) => ip.octets(),
    }
}

#[cfg(test)]
mod test {
    use super::{
        Comparer, DatetimeTextComparer, GitignoreComparer, IpComparer, NetworkComparer,
        NumberedTextComparer, PathComparer, PathType, TextComparer,
    };
    use crate::collation::collator_for_locale;
    use std::cmp::Ordering;
    use test_case::test_case;
    use test_log::test;

    struct Case {
        name: &'static str,
        input: Vec<&'static str>,
        expect: Vec<&'static str>,
        #[allow(clippy::struct_field_names)]
        case_insensitive: bool,
        locale: Option<&'static str>,
    }

    #[test]
    fn text_comparer() {
        for mut c in cases_from(TEXT_TEST_CASES) {
            println!("# text - {}", c.name);
            let tc = TextComparer {
                collator: c
                    .locale
                    .map(|l| collator_for_locale(l, c.case_insensitive).unwrap()),
                case_insensitive: c.case_insensitive,
            };
            c.input.sort_by(|a, b| tc.cmp(a, b).unwrap());
            assert_eq!(c.input, c.expect);
        }
    }

    #[test]
    fn numbered_text_comparer() {
        for mut c in cases_from(TEXT_TEST_CASES)
            .into_iter()
            .chain(cases_from(NUMBERED_TEXT_TEST_CASES))
        {
            println!("# numbered text - {}", c.name);
            let ntc = NumberedTextComparer {
                collator: c
                    .locale
                    .map(|l| collator_for_locale(l, c.case_insensitive).unwrap()),
                case_insensitive: c.case_insensitive,
            };
            c.input.sort_by(|a, b| ntc.cmp(a, b).unwrap());
            assert_eq!(c.input, c.expect);
        }
    }

    // `1.0` and `1` are the same number written two ways, so the text after them decides.
    // Comparing the whole lines as text would put `1 b` first instead, since a space sorts before
    // a `.`.
    #[test_case("1.0 a", "1 b", Ordering::Less ; "a decimal and an integer")]
    #[test_case("01 a", "1 b", Ordering::Less ; "a leading zero")]
    #[test_case("1 b", "1.0 a", Ordering::Greater ; "the integer on the left")]
    #[test_case("0 b", "0.00 a", Ordering::Greater ; "zero")]
    #[test_case("1.50 b", "1.5 a", Ordering::Greater ; "a trailing zero")]
    fn numbered_text_comparer_sorts_equal_numbers_by_the_text_after_them(
        str1: &str,
        str2: &str,
        expect: Ordering,
    ) {
        let ntc = NumberedTextComparer {
            collator: None,
            case_insensitive: false,
        };
        assert_eq!(ntc.cmp(str1, str2).unwrap(), expect);
    }

    // The first pair rounds to the same `f64`, so parsing the numbers as floats would call them
    // equal and sort these lines by the text after the number.
    #[test_case("9007199254740992 b", "9007199254740993 a", Ordering::Less ; "integers past 2^53")]
    #[test_case("0.10000000000000001 b", "0.1 a", Ordering::Greater ; "a long fraction")]
    #[test_case("10 b", "9 a", Ordering::Greater ; "more digits")]
    #[test_case("010 b", "9 a", Ordering::Greater ; "more digits after a leading zero")]
    #[test_case("0.5 b", "0.49 a", Ordering::Greater ; "a shorter fraction that is larger")]
    #[test_case("0.5 b", "0.51 a", Ordering::Less ; "a shorter fraction that is smaller")]
    #[test_case("0.9 b", "1 a", Ordering::Less ; "a fraction and an integer")]
    #[test_case("00 b", "0 a", Ordering::Greater ; "zeros of different lengths")]
    fn numbered_text_comparer_compares_numbers_exactly(str1: &str, str2: &str, expect: Ordering) {
        let ntc = NumberedTextComparer {
            collator: None,
            case_insensitive: false,
        };
        assert_eq!(ntc.cmp(str1, str2).unwrap(), expect);
    }

    // Numbers this long are infinity as an `f64`, so as floats they would all be the same number.
    #[test]
    fn numbered_text_comparer_compares_numbers_too_large_for_a_float() {
        let ntc = NumberedTextComparer {
            collator: None,
            case_insensitive: false,
        };
        let smaller = format!("{}1 b", "9".repeat(400));
        let larger = format!("{}2 a", "9".repeat(400));
        assert_eq!(ntc.cmp(&smaller, &larger).unwrap(), Ordering::Less);
    }

    #[test]
    fn datetime_text_comparer() {
        for mut c in cases_from(TEXT_TEST_CASES)
            .into_iter()
            .chain(cases_from(DATETIME_TEXT_TEST_CASES))
        {
            println!("# datetime text - {}", c.name);
            let dtc = DatetimeTextComparer {
                collator: c
                    .locale
                    .map(|l| collator_for_locale(l, c.case_insensitive).unwrap()),
                case_insensitive: c.case_insensitive,
            };
            c.input.sort_by(|a, b| dtc.cmp(a, b).unwrap());
            assert_eq!(c.input, c.expect);
        }
    }

    // The `+02:00` line is an hour earlier than the `Z` line, which sorting by text alone gets
    // backwards. So these only come out right if the datetime is parsed even though text follows
    // it.
    #[test]
    fn datetime_text_comparer_parses_a_datetime_that_has_text_after_it() {
        let dtc = datetime_text_comparer_without_locale();
        assert_eq!(
            dtc.cmp("2019-02-01T10:00:00+02:00 a", "2019-02-01T09:00:00Z a")
                .unwrap(),
            Ordering::Less,
        );
    }

    // These two are the same instant, so the text after them decides. Comparing the whole lines as
    // text would put the `08:00` line first instead.
    #[test]
    fn datetime_text_comparer_sorts_equal_datetimes_by_the_text_after_them() {
        let dtc = datetime_text_comparer_without_locale();
        assert_eq!(
            dtc.cmp("2019-02-01T08:00:00Z b", "2019-02-01T10:00:00+02:00 a")
                .unwrap(),
            Ordering::Greater,
        );
    }

    // A date with no time used to get the time of day at the moment it was parsed, so two copies
    // of the same date compared as unequal, and which one came first depended on which was parsed
    // first.
    #[test]
    fn datetime_text_comparer_gives_a_date_with_no_time_a_fixed_time() {
        let dtc = datetime_text_comparer_without_locale();
        assert_eq!(
            dtc.cmp("2019-02-01", "2019-02-01").unwrap(),
            Ordering::Equal,
        );
        assert_eq!(
            dtc.cmp("2019-02-01", "2019-02-01T00:00:00Z").unwrap(),
            Ordering::Equal,
            "a date with no time is midnight UTC",
        );
        assert!(
            dtc.is_ordered("2019-02-01", "2019-02-01", true).unwrap(),
            "two copies of a date are in order when sorting in reverse",
        );
    }

    // The parser fills in today's date for a time with no date, and today's day for a year and
    // month with no day. Taking those as datetimes would make the order change from one day to the
    // next, so they are lines without a datetime, which sort after lines with one.
    #[test_case("12:30 b", "2030-01-01 a" ; "a time with no date")]
    #[test_case("12:30:00 +02:00 b", "2030-01-01 a" ; "a time and time zone with no date")]
    #[test_case("2021-02 b", "2030-01-01 a" ; "a year and month with no day")]
    #[test_case("2021.02 b", "2030-01-01 a" ; "a year and month with a dot")]
    // The parser does not recognize this, so it is not a datetime either.
    #[test_case("2017-1-12 b", "2030-01-01 a" ; "a date with no zero padding")]
    fn datetime_text_comparer_does_not_take_a_partial_date_as_a_datetime(str1: &str, str2: &str) {
        let dtc = datetime_text_comparer_without_locale();
        assert_eq!(dtc.cmp(str1, str2).unwrap(), Ordering::Greater);
    }

    fn datetime_text_comparer_without_locale() -> DatetimeTextComparer {
        DatetimeTextComparer {
            collator: None,
            case_insensitive: false,
        }
    }

    #[test]
    fn path_comparer() {
        for mut c in cases_from(PATH_TEST_CASES) {
            println!("# path - {}", c.name);
            let pc = PathComparer {
                collator: c
                    .locale
                    .map(|l| collator_for_locale(l, c.case_insensitive).unwrap()),
                case_insensitive: c.case_insensitive,
                path_type: if c.name.contains("Windows") {
                    PathType::Windows
                } else {
                    PathType::Unix
                },
            };
            c.input.sort_by(|a, b| pc.cmp(a, b).unwrap());
            assert_eq!(c.input, c.expect);
        }
    }

    #[test_case("b", "a", false, false ; "b before a is out of order going up")]
    #[test_case("a", "b", false, true ; "a before b is in order going up")]
    #[test_case("a", "b", true, false ; "a before b is out of order going down")]
    #[test_case("b", "a", true, true ; "b before a is in order going down")]
    #[test_case("a", "a", false, true ; "equal lines are in order going up")]
    #[test_case("a", "a", true, true ; "equal lines are in order going down too")]
    fn is_ordered_only_flags_a_real_violation(
        first: &str,
        second: &str,
        reverse: bool,
        expect: bool,
    ) {
        let tc = TextComparer {
            collator: None,
            case_insensitive: false,
        };
        assert_eq!(tc.is_ordered(first, second, reverse).unwrap(), expect);
    }

    #[test]
    fn gitignore_comparer() {
        for mut c in cases_from(GITIGNORE_TEST_CASES) {
            println!("# gitignore - {}", c.name);
            let gc = GitignoreComparer::new(
                c.locale
                    .map(|l| collator_for_locale(l, c.case_insensitive).unwrap()),
                c.case_insensitive,
            );
            c.input.sort_by(|a, b| gc.cmp(a, b).unwrap());
            assert_eq!(c.input, c.expect);
        }
    }

    #[test]
    fn ip_comparer() {
        for mut c in cases_from(IP_TEST_CASES) {
            println!("# ip - {}", c.name);
            let ic = IpComparer;
            c.input.sort_by(|a, b| ic.cmp(a, b).unwrap());
            assert_eq!(c.input, c.expect);
        }
    }

    #[test]
    fn network_comparer() {
        for mut c in cases_from(NETWORK_TEST_CASES) {
            println!("# network - {}", c.name);
            let nc = NetworkComparer;
            c.input.sort_by(|a, b| nc.cmp(a, b).unwrap());
            assert_eq!(c.input, c.expect);
        }
    }

    // An IPv4-mapped IPv6 address has a `.` in it, which used to send it to the IPv4 parser, so it
    // could not be parsed at all.
    #[test_case("::ffff:1.2.3.4", "::1", Ordering::Greater ; "two IPv6 addresses")]
    #[test_case("1.2.3.4", "::ffff:1.2.3.4", Ordering::Less ; "IPv4 sorts before IPv6")]
    fn ip_comparer_parses_ipv4_mapped_ipv6_addresses(str1: &str, str2: &str, expect: Ordering) {
        assert_eq!(IpComparer.cmp(str1, str2).unwrap(), expect);
    }

    fn cases_from(cases_text: &'static str) -> Vec<Case> {
        cases_text
            .split("====\n")
            .map(|case| {
                let mut elts = case.split("----\n");
                let name = elts.next().unwrap().trim();
                let input = elts.next().unwrap().lines().collect();
                let expect = elts.next().unwrap().lines().collect();
                let case_insensitive = match elts.next() {
                    Some("false\n") | None => false,
                    Some("true\n") => true,
                    Some(ci) => panic!("unknown case-insensitive value: {ci}"),
                };
                let locale = elts.next().map(str::trim);
                Case {
                    name,
                    input,
                    expect,
                    case_insensitive,
                    locale,
                }
            })
            .collect()
    }

    const TEXT_TEST_CASES: &str = r"
ASCII with no locale
----
go
bears
above
And
all
home
----
And
above
all
bears
go
home
----
false
====
ASCII with no locale, case-insensitive
----
go
bears
above
And
all
home
----
above
all
And
bears
go
home
----
true
====
ASCII with en-US locale
----
go
bears
above
And
all
home
----
above
all
And
bears
go
home
----
false
----
en-US
====
Unicode text with de-DE locale
----
zoo
foo
öoo
----
foo
öoo
zoo
----
false
----
de-DE
====
Unicode text with sv-SE locale
----
zoo
foo
öoo
----
foo
zoo
öoo
----
false
----
sv-SE
";

    const NUMBERED_TEXT_TEST_CASES: &str = r"
numbered ASCII with no locale
----
120001 go
0. bears
15 - above
5. And
1. all
5. act
2. home
----
0. bears
1. all
2. home
5. And
5. act
15 - above
120001 go
----
false
====
numbered ASCII with no locale, case-insensitive
----
120001 go
0. bears
15 - above
5. And
1. all
5. act
2. home
----
0. bears
1. all
2. home
5. act
5. And
15 - above
120001 go
----
true
====
numbered Unicode with de-DE locale
----
3. zoo
1. foo
2. öoo
2. zoo
----
1. foo
2. öoo
2. zoo
3. zoo
----
false
----
de-DE
====
numbered Unicode with sv-Se locale
----
3. zoo
1. foo
2. öoo
2. zoo
----
1. foo
2. zoo
2. öoo
3. zoo
----
false
----
sv-SE
====
mixed numbered and unnumbered
----
10. x
aloe
27. bar
love
1. hello
----
1. hello
10. x
27. bar
aloe
love
----
false
====
numbered text with decimal numbers
----
10.1 - x
27.2314 - bar
1.00 - hello
----
1.00 - hello
10.1 - x
27.2314 - bar
----
false
";

    const DATETIME_TEXT_TEST_CASES: &str = r"
datetime ASCII text with no locale
----
2017-01-12 hello
2014-05-07 foo
2018-12-30 bar
2014-05-07 FUN
----
2014-05-07 FUN
2014-05-07 foo
2017-01-12 hello
2018-12-30 bar
----
false
====
datetime ASCII text with no locale, case-insensitive
----
2017-01-12 hello
2014-05-07 foo
2018-12-30 bar
2014-05-07 FUN
----
2014-05-07 foo
2014-05-07 FUN
2017-01-12 hello
2018-12-30 bar
----
true
====
datetime ASCII text with de-DE locale
----
2017-01-12 hello
2014-05-07 zoo
2018-12-30 bar
2014-05-07 öoo
----
2014-05-07 öoo
2014-05-07 zoo
2017-01-12 hello
2018-12-30 bar
----
false
----
de-DE
====
datetime ASCII text with sv-SE locale
----
2017-01-12 hello
2014-05-07 zoo
2018-12-30 bar
2014-05-07 öoo
----
2014-05-07 zoo
2014-05-07 öoo
2017-01-12 hello
2018-12-30 bar
----
false
----
sv-SE
====
mixed datetime and non-datetime
----
2017-01-12 hello
no dt
also none
1973-01-01 and
----
1973-01-01 and
2017-01-12 hello
also none
no dt
----
false
====
datetime and dates
----
2017-01-12T10:00:00-05:00
2017-01-12T01:00:37Z
1991-01-02
2017-01-12T14:01:01Z
----
1991-01-02
2017-01-12T01:00:37Z
2017-01-12T14:01:01Z
2017-01-12T10:00:00-05:00
----
false
";

    const PATH_TEST_CASES: &str = r"
path with ASCII text
----
/foo
/bar
baz/quux
a/q
C:\
/X
/A
----
/A
/X
/bar
/foo
C:\
a/q
baz/quux
----
false
====
path with ASCII text, case-insensitive
----
/foo
/bar
baz/quux
a/q
C:\
/X
/A
----
/A
/bar
/foo
/X
C:\
a/q
baz/quux
----
true
====
path with ASCII text, depth sorts before path content
----
/zzz
/bbb
/xxx/a
/aaaaaa/q/r
----
/bbb
/zzz
/xxx/a
/aaaaaa/q/r
----
false
====
Windows ASCII path
----
C:\foo
\a\b
\b
C:\bar
E:\a
B:\x
C:\a\b\c
C:\a\b
----
B:\x
C:\bar
C:\foo
C:\a\b
C:\a\b\c
E:\a
\b
\a\b
----
false
====
Unix Unicode path with de-DE locale
----
/foo
/bar
baz/quux
/zoo
a/q
/öoo
C:\\
/X
/A
----
/A
/bar
/foo
/öoo
/X
/zoo
C:\\
a/q
baz/quux
----
false
----
de-DE
====
Unix Unicode path with sv-SE locale
----
/foo
/bar
baz/quux
/zoo
a/q
/öoo
C:\\
/X
/A
----
/A
/bar
/foo
/X
/zoo
/öoo
C:\\
a/q
baz/quux
----
false
----
sv-SE
";

    // These cases exercise the comparer on a flat list of lines. They do not test gitignore sorting
    // end to end. The comparer never sees the blocks that `gitignore::Grouper` cuts the file into,
    // so some of the orderings below cannot come out of the tool: a negation and a plain pattern
    // land in different blocks and are never compared against each other. See
    // `src/test-cases/gitignore.test` for the whole pipeline.
    const GITIGNORE_TEST_CASES: &str = r"
the leading bang is ignored when comparing
----
!important.log
*.log
!vendor/keep
/target
----
*.log
!important.log
/target
!vendor/keep
----
false
====
markers do not split up related patterns
----
node_modules
target
/node_modules
node_modules/
/target/
----
/node_modules
node_modules/
node_modules
/target/
target
----
false
====
patterns sort as plain text, not by depth
----
zzz
bbb
xxx/a
aaaaaa/q/r
----
aaaaaa/q/r
bbb
xxx/a
zzz
----
false
====
every spelling of one pattern sorts together
----
zzz
/**/foo
foo
**/a/b
**/foo
a/b
----
**/a/b
a/b
foo
**/foo
/**/foo
zzz
----
false
====
escaped bang is not a negation
----
!foo
\!foo
bar
----
\!foo
bar
!foo
----
false
====
case-insensitive
----
!Zed
Foo
bar
!alpha
----
!alpha
bar
Foo
!Zed
----
true
====
with sv-SE locale
----
zoo
foo
öoo
----
foo
zoo
öoo
----
false
----
sv-SE
====
with de-DE locale, where `ö` sorts with `o` instead of after `z`
----
zoo
!öoo
/öoo
foo
----
foo
/öoo
!öoo
zoo
----
false
----
de-DE
";

    const IP_TEST_CASES: &str = r"
ip with just IPv4
----
1.1.1.1
0.1.255.255
123.100.125.242
1.255.0.0
----
0.1.255.255
1.1.1.1
1.255.0.0
123.100.125.242
====
ip with just IPv6
----
::1
::0
9876::fe01:1234:457f
1234::
----
::0
::1
1234::
9876::fe01:1234:457f
====
ip with mixed IPv4 and IPv6
----
::1
::0
255.255.255.255
::1234
9876::fe01:1234:457f
1.2.3.4
1234::
----
1.2.3.4
255.255.255.255
::0
::1
::1234
1234::
9876::fe01:1234:457f
";

    const NETWORK_TEST_CASES: &str = r"
network with just IPv4
----
1.1.1.1/32
0.1.255.0/24
123.100.125.0/25
1.255.0.0/17
1.255.0.0/16
----
0.1.255.0/24
1.1.1.1/32
1.255.0.0/16
1.255.0.0/17
123.100.125.0/25
====
network with just IPv6
----
::1/128
::0/127
::0/42
9876::fe01:1234:0/24
1234::/90
----
::0/42
::0/127
::1/128
1234::/90
9876::fe01:1234:0/24
====
network with mixed IPv4 and IPv6
----
::1/128
::0/127
1.2.3.0/18
::0/42
1.2.3.0/16
9876::fe01:1234:0/24
255.255.255.0/25
1234::/90
----
1.2.3.0/16
1.2.3.0/18
255.255.255.0/25
::0/42
::0/127
::1/128
1234::/90
9876::fe01:1234:0/24
";
}
