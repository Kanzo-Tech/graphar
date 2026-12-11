//! How a literal is stored: the column type of each datatype, the value a lexical form is, and
//! the canonical lexical form a stored value gives back.

use oxrdf::Term;

use crate::XSD;
use crate::schema::Storage;

/// **A node as it is stored**: an IRI as itself, a blank node as its label, as given — the graph
/// is one document, and its producer's labels already name one node each, which HDT's dictionary
/// relies on too (Fernández et al., JWS 2013). The two never meet: an IRI has a scheme and a `:`
/// (RFC 3987 §2.2), a label never has one (Turtle's `BLANK_NODE_LABEL`), and the type of a table
/// or column says which it holds. `None` for a literal.
pub(crate) fn node(term: &Term) -> Option<String> {
    match term {
        Term::NamedNode(n) => Some(n.as_str().to_owned()),
        Term::BlankNode(b) => Some(b.as_str().to_owned()),
        _ => None,
    }
}

/// The column type that holds literals of `datatype`.
///
/// Typed are the datatypes a GraphAr column holds the value of: `xsd:integer` and `xsd:long`
/// (`int64`), `xsd:int` (`int32`), `xsd:boolean`, `xsd:date` without a time zone, `xsd:double`
/// (`double`) and `xsd:float` (`float`) — the two are IEEE 754 binary64 and binary32 (XML Schema
/// 1.1 Part 2 §3.3.5, §3.3.4), which is what GraphAr's `double` and `float` are — and
/// `xsd:dateTimeStamp` (`timestamp`, "milliseconds since the Unix epoch"). A literal reads
/// back in its canonical form ([`lexical_of`]), as an integer's does; a host that renders the
/// column with its engine's text writes another lexical form of the same value, which RDF 1.1
/// Concepts §3.3 makes the same literal. Everything else is kept as text with its datatype in the
/// mapping: GraphAr has no decimal, and an `xsd:dateTime` need not name an instant.
///
/// **A year is GraphAr's user-defined `year`.** GraphAr has no year, and a year kept as text is one no
/// reader can put on a time axis without the mapping to say what it is: every reader of the graph
/// reads its column types, and only this crate's reads its mapping. So an `xsd:gYear` is declared
/// through the format's own extension point (`gar/v1 (year)`, format.md *Property Data Types*), its
/// year number an `int32`, as `langString` is declared over a struct. A year with a time zone is
/// refused, as a date with one is.
///
/// **An instant is `xsd:dateTimeStamp`.** XML Schema 1.1 Part 2 §3.4.28 derives it from
/// `xsd:dateTime` by requiring the time zone, so each of its values is a point in time, which is
/// what a `timestamp` holds; an `xsd:dateTime` may have no zone, a wall-clock reading no column
/// here can hold as an instant, and is kept as text. A `timestamp` holds no offset, so an instant
/// reads back in UTC: `15:00:00+01:00` as `14:00:00Z`. §3.3.7 makes the two equal and not
/// identical (the offset is the value's seventh property); this crate keeps the instant and drops
/// the offset, as it keeps a double's value and drops its lexical form. A fraction finer than a
/// millisecond is refused.
///
/// In 0.1.0-alpha.6 `xsd:dateTime` was the `timestamp` and one with no zone was refused, which
/// refused every date-time R2RML writes for a SQL `TIMESTAMP`. The datatype that names an instant
/// is the one to store as one; a reader that needs a wall-clock reading on a time axis is what
/// would bring the other back, as a second column type.
///
/// Until 0.1.0-alpha.5 a float was text too, on the ground that engines disagree on which text a
/// cast writes. That held a number no reader could chart, map or compare, to keep a lexical form no
/// reader asked for; a reader that needs the producer's exact text is the one thing that would
/// bring it back.
pub(crate) fn storage_of(datatype: &str) -> Storage {
    match datatype.strip_prefix(XSD) {
        Some("integer" | "long") => Storage::Int64,
        Some("int") => Storage::Int32,
        Some("boolean") => Storage::Bool,
        Some("date") => Storage::Date,
        Some("dateTimeStamp") => Storage::Timestamp,
        Some("gYear") => Storage::Year,
        Some("double") => Storage::Double,
        Some("float") => Storage::Float,
        _ => Storage::String,
    }
}

/// A typed value parsed from a lexical form.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Text(String),
    Int64(i64),
    Int32(i32),
    Bool(bool),
    /// Days since 1970-01-01.
    Date(i32),
    /// Milliseconds since 1970-01-01T00:00:00Z.
    Timestamp(i64),
    /// A year number: XML Schema 1.1's, where 0 is 1 BCE.
    Year(i32),
    Double(f64),
    Float(f32),
}

/// The value of `lexical` in a column of `storage`, if it is a lexical form of a value the column
/// holds. A form that is not canonical (`+1`, `01`, `1` for `true`, `1.5` for `1.5E0`) is its
/// value, and reads back in the canonical form: RDF 1.1 Concepts §3.3 makes the two literals denote
/// one value, and the round trip is equality up to canonical lexical form. A date with a time zone,
/// or outside years 0001 to 9999, and an integer out of the column's range are values no column
/// here holds.
pub(crate) fn parse(storage: Storage, lexical: &str) -> Option<Value> {
    // Rust's integer parse takes XML Schema's `[+-]?[0-9]+` and nothing else.
    Some(match storage {
        Storage::String | Storage::LangString => Value::Text(lexical.to_owned()),
        Storage::Int64 => Value::Int64(lexical.parse().ok()?),
        Storage::Int32 => Value::Int32(lexical.parse().ok()?),
        Storage::Bool => match lexical {
            "true" | "1" => Value::Bool(true),
            "false" | "0" => Value::Bool(false),
            _ => return None,
        },
        Storage::Date => Value::Date(date(lexical)?),
        Storage::Timestamp => Value::Timestamp(date_time(lexical)?),
        Storage::Year => Value::Year(year(lexical)?),
        Storage::Double => Value::Double(floating(lexical)?),
        Storage::Float => Value::Float(floating(lexical)?),
    })
}

/// The lexical form of a stored value.
pub(crate) fn lexical_of(value: &Value) -> String {
    match value {
        Value::Text(t) => t.clone(),
        Value::Int64(i) => i.to_string(),
        Value::Int32(i) => i.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Date(days) => civil(*days),
        Value::Timestamp(ms) => instant(*ms),
        Value::Year(y) => year_text(*y),
        Value::Double(v) => canonical_float(*v, format!("{v:E}")),
        Value::Float(v) => canonical_float(f64::from(*v), format!("{v:E}")),
    }
}

/// An `xsd:double` or `xsd:float` lexical form, XML Schema 1.1 Part 2 §3.3.5.1's
/// `(\+|-)?([0-9]+(\.[0-9]*)?|\.[0-9]+)([Ee](\+|-)?[0-9]+)?|(\+|-)?INF|NaN`, as its value.
/// Rust's parse takes that grammar's numbers and more — `inf`, `infinity` and `nan` in any case —
/// so the form is checked against the grammar first.
fn floating<F: std::str::FromStr + From<f32>>(text: &str) -> Option<F> {
    match text {
        "INF" | "+INF" => return Some(F::from(f32::INFINITY)),
        "-INF" => return Some(F::from(f32::NEG_INFINITY)),
        "NaN" => return Some(F::from(f32::NAN)),
        _ => {}
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (mantissa, exponent) = unsigned
        .split_once(['e', 'E'])
        .map_or((unsigned, None), |(m, e)| (m, Some(e)));
    let digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
    let mantissa_ok = match mantissa.split_once('.') {
        Some((whole, fraction)) => {
            digits(whole) && digits(fraction) && !(whole.is_empty() && fraction.is_empty())
        }
        None => !mantissa.is_empty() && digits(mantissa),
    };
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && digits(e)
    });
    if !(mantissa_ok && exponent_ok) {
        return None;
    }
    text.parse().ok()
}

/// XML Schema 1.1 Part 2's canonical mapping of a double or float (§3.3.5.2, §3.3.4.2): `INF`,
/// `-INF`, `NaN`, `0.0E0` (`-0.0E0` for negative zero), else one non-zero digit before the point,
/// at least one after it, and the shortest exponent — `1.5E0`, `1.0E2`, `-2.5E-3`. `scientific` is
/// Rust's `{:E}` of the value at its own width, which is already the shortest digits that read back
/// as it; only the `.0` of a whole mantissa is added.
fn canonical_float(value: f64, scientific: String) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "INF" } else { "-INF" }.to_owned();
    }
    let (mantissa, exponent) = scientific
        .split_once('E')
        .expect("`{:E}` writes an exponent");
    if mantissa.contains('.') {
        scientific
    } else {
        format!("{mantissa}.0E{exponent}")
    }
}

/// `YYYY-MM-DD`, years 0001 to 9999 and no time zone, as days since the epoch.
fn date(text: &str) -> Option<i32> {
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        text.get(r.clone())
            .filter(|s| s.bytes().all(|c| c.is_ascii_digit()))?
            .parse()
            .ok()
    };
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days_in = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if y == 0 || !(1..=12).contains(&m) || d < 1 || d > days_in[(m - 1) as usize] {
        return None;
    }
    i32::try_from(days_from_civil(y, m, d)).ok()
}

/// An `xsd:dateTimeStamp`, XML Schema 1.1 Part 2 §3.3.7.1's `xsd:dateTime` grammar with the time zone
/// §3.4.28 requires,
/// `YYYY-MM-DDThh:mm:ss(.s+)?(Z|(+|-)hh:mm)` in years 0001 to 9999, as milliseconds since the epoch:
/// `24:00:00` is the first instant of the next day, an offset is at most `14:00`, and a fraction's
/// digits past the third must be zeros.
/// An `xsd:gYear` with no time zone: XML Schema 1.1 Part 2 §3.3.11.1's `yearFrag`, `-?` then four
/// digits or more, none leading but where four need it (`0050`, not `050` or `00050`). A year with a
/// time zone is a value no column here holds, as a date with one is, and a year past `int32` is too.
fn year(text: &str) -> Option<i32> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let well_formed = digits.len() >= 4
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits.len() == 4 || !digits.starts_with('0'));
    if !well_formed {
        return None;
    }
    text.parse().ok()
}

/// A year's canonical lexical form: four digits at least, and a `-` before a year before 0.
fn year_text(y: i32) -> String {
    let sign = if y < 0 { "-" } else { "" };
    format!("{sign}{:04}", y.unsigned_abs())
}

fn date_time(text: &str) -> Option<i64> {
    let (day, rest) = text.split_once('T')?;
    let days = i64::from(date(day)?);
    let b = rest.as_bytes();
    if b.len() < 8 || b[2] != b':' || b[5] != b':' {
        return None;
    }
    let num = |s: &str| -> Option<i64> {
        (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    };
    let (h, m, s) = (num(&rest[0..2])?, num(&rest[3..5])?, num(&rest[6..8])?);
    let after = &rest[8..];
    let zone_at = after.find(['Z', '+', '-'])?;
    let (fraction, zone) = after.split_at(zone_at);
    let ms = match fraction.strip_prefix('.') {
        None if fraction.is_empty() => 0,
        Some(digits) if !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()) => {
            let (kept, finer) = digits.split_at(digits.len().min(3));
            if finer.bytes().any(|c| c != b'0') {
                return None;
            }
            num(&format!("{kept:0<3}"))?
        }
        _ => return None,
    };
    let offset = match zone {
        "Z" => 0,
        _ => {
            let z = zone.as_bytes();
            if z.len() != 6 || z[3] != b':' {
                return None;
            }
            let (zh, zm) = (num(&zone[1..3])?, num(&zone[4..6])?);
            if zm > 59 || zh * 60 + zm > 14 * 60 {
                return None;
            }
            let minutes = zh * 60 + zm;
            if z[0] == b'-' { -minutes } else { minutes }
        }
    };
    let end_of_day = h == 24 && m == 0 && s == 0 && ms == 0;
    if !(h < 24 || end_of_day) || m > 59 || s > 59 {
        return None;
    }
    Some((((days * 24 + h) * 60 + m - offset) * 60 + s) * 1000 + ms)
}

/// XML Schema 1.1 Part 2's canonical form of an instant, in UTC (§3.3.7.2): `YYYY-MM-DDThh:mm:ss`,
/// the fraction without trailing zeros and none at all when whole, then `Z`.
fn instant(ms: i64) -> String {
    let (days, of_day) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (h, m, s, frac) = (
        of_day / 3_600_000,
        of_day / 60_000 % 60,
        of_day / 1000 % 60,
        of_day % 1000,
    );
    let day = civil(i32::try_from(days).expect("a day the column holds"));
    let fraction = if frac == 0 {
        String::new()
    } else {
        format!(".{frac:03}").trim_end_matches('0').to_owned()
    };
    format!("{day}T{h:02}:{m:02}:{s:02}{fraction}Z")
}

/// Howard Hinnant's `days_from_civil`.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Howard Hinnant's `civil_from_days`, as `YYYY-MM-DD`.
pub(crate) fn civil(days: i32) -> String {
    let z = i64::from(days) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lexical_form_is_its_value_and_reads_back_canonical() {
        assert_eq!(parse(Storage::Int64, "42"), Some(Value::Int64(42)));
        for (form, canonical) in [("+1", "1"), ("01", "1"), ("-0", "0"), ("066472", "66472")] {
            let value = parse(Storage::Int64, form).expect(form);
            assert_eq!(lexical_of(&value), canonical, "{form}");
        }
        for not in ["1.0", " 1", "", "99999999999999999999"] {
            assert_eq!(parse(Storage::Int64, not), None, "{not}");
        }
        assert_eq!(parse(Storage::Int32, "3000000000"), None);
        assert_eq!(parse(Storage::Bool, "1"), Some(Value::Bool(true)));
        assert_eq!(parse(Storage::Bool, "yes"), None);
        assert_eq!(parse(Storage::Date, "1970-01-01"), Some(Value::Date(0)));
        assert_eq!(
            parse(Storage::Date, "2024-02-29"),
            Some(Value::Date(19_782))
        );
        for not in [
            "2023-02-29",
            "2024-02-29Z",
            "0000-01-01",
            "24-01-01",
            "2024-1-01",
        ] {
            assert_eq!(parse(Storage::Date, not), None, "{not}");
        }
    }

    #[test]
    fn a_double_is_its_value_and_reads_back_canonical() {
        for (form, canonical) in [
            ("1.5", "1.5E0"),
            ("1.5E0", "1.5E0"),
            ("100", "1.0E2"),
            ("+100.", "1.0E2"),
            (".25", "2.5E-1"),
            ("-0.0025e0", "-2.5E-3"),
            ("0", "0.0E0"),
            ("-0", "-0.0E0"),
            ("40.639751", "4.0639751E1"),
            ("INF", "INF"),
            ("+INF", "INF"),
            ("-INF", "-INF"),
            ("NaN", "NaN"),
        ] {
            let value = parse(Storage::Double, form).expect(form);
            assert_eq!(lexical_of(&value), canonical, "{form}");
        }
        // Shortest digits at the float's own width, not the double's it widens to.
        let tenth = parse(Storage::Float, "0.1").expect("a float");
        assert_eq!(lexical_of(&tenth), "1.0E-1");
        for not in [
            "", ".", "1e", "e5", "1.5.0", " 1", "inf", "Infinity", "nan", "-NaN", "0x10", "1_0",
        ] {
            assert_eq!(parse(Storage::Double, not), None, "{not}");
        }
        // The canonical form is a lexical form of the value it came from.
        for v in [1.5, 1e300, -7.0e-310, 123_456.789] {
            let back = lexical_of(&Value::Double(v));
            assert_eq!(
                parse(Storage::Double, &back),
                Some(Value::Double(v)),
                "{back}"
            );
        }
    }

    #[test]
    fn a_year_is_the_user_defined_year_and_reads_back_canonical() {
        assert_eq!(storage_of(&format!("{XSD}gYear")), Storage::Year);
        assert_eq!(Storage::Year.user_defined(), Some("year"));
        for (form, value, canonical) in [
            ("1901", 1901, "1901"),
            ("0033", 33, "0033"),
            ("-0044", -44, "-0044"),
            ("12345", 12345, "12345"),
        ] {
            assert_eq!(
                parse(Storage::Year, form),
                Some(Value::Year(value)),
                "{form}"
            );
            assert_eq!(lexical_of(&Value::Year(value)), canonical);
        }
        // A time zone, too few digits, a leading zero past four, a sign `+`: no year here.
        for form in ["1901Z", "1901+01:00", "901", "01901", "+1901", ""] {
            assert_eq!(parse(Storage::Year, form), None, "{form}");
        }
    }

    #[test]
    fn an_instant_is_a_timestamp_and_a_wall_clock_reading_is_text() {
        assert_eq!(
            storage_of(&format!("{XSD}dateTimeStamp")),
            Storage::Timestamp
        );
        assert_eq!(storage_of(&format!("{XSD}dateTime")), Storage::String);
    }

    #[test]
    fn a_date_time_is_its_instant_and_reads_back_in_utc() {
        for (form, canonical) in [
            ("1970-01-01T00:00:00Z", "1970-01-01T00:00:00Z"),
            ("2010-02-14T15:32:10.447+00:00", "2010-02-14T15:32:10.447Z"),
            ("2010-02-14T15:32:10.4470-00:00", "2010-02-14T15:32:10.447Z"),
            ("2010-02-14T15:32:10.500Z", "2010-02-14T15:32:10.5Z"),
            ("2024-03-01T00:30:00+01:00", "2024-02-29T23:30:00Z"),
            ("1969-12-31T23:59:59.999Z", "1969-12-31T23:59:59.999Z"),
            ("2024-12-31T24:00:00Z", "2025-01-01T00:00:00Z"),
            ("2024-01-01T00:00:00-14:00", "2024-01-01T14:00:00Z"),
        ] {
            let value = parse(Storage::Timestamp, form).expect(form);
            assert_eq!(lexical_of(&value), canonical, "{form}");
            assert_eq!(
                parse(Storage::Timestamp, canonical),
                Some(value),
                "{canonical}"
            );
        }
        for not in [
            "2010-02-14T15:32:10",
            "2010-02-14T15:32:10.447",
            "2010-02-14T15:32:10.4471Z",
            "2010-02-14T24:00:01Z",
            "2010-02-14T15:60:00Z",
            "2010-02-14T15:32:10+14:01",
            "2010-02-14T15:32:10+1:00",
            "2010-02-14T15:32:10.Z",
            "2010-02-14 15:32:10Z",
            "2010-02-30T00:00:00Z",
            "2010-02-14",
        ] {
            assert_eq!(parse(Storage::Timestamp, not), None, "{not}");
        }
    }

    #[test]
    fn a_date_reads_back_as_itself_across_four_centuries() {
        for days in (-719_162..2_932_896).step_by(997) {
            assert_eq!(date(&civil(days)), Some(days));
        }
    }
}
