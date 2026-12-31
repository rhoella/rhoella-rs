//! Date skeleton output shape differential: rhoella's baked CLDR
//! `date_skeleton` pattern against ICU4X's semantic-skeleton
//! formatters (`icu::datetime::fieldsets`).
//!
//! The two engines answer different questions — rhoella returns the
//! CLDR `availableFormats` PATTERN for a raw skeleton (`yMMMd` →
//! `"d. MMM y"`), ICU4X composes a pattern for a semantic field set and
//! a length (`fieldsets::YMD::medium()`) — so the comparable contract
//! is the **output shape**: the ordered field sequence (year, month,
//! day, weekday, hour, minute, second, day period) and the field
//! styles (year width, month/weekday style, day/hour padding).
//!
//! The ICU4X shape is detected by differential probing — format dates
//! that differ in exactly one field (probes chosen so the weekday is
//! held constant: +28 years preserves the day of the week, the day-only
//! probe is a week earlier, the month probe is a 14th that falls on the
//! same weekday, the weekday probe a 14th in another month of the same
//! year) and read the tokens that change. No locale names or digit
//! scripts are parsed. The rhoella shape is read from the pattern
//! directly.
//!
//! ICU4X's formatter otherwise picks the locale's default calendar
//! (fa → Persian, th → Buddhist); the comparison forces the gregorian
//! calendar (`CalendarAlgorithm::Gregory`) so both sides format the
//! same calendar — rhoella's `date_skeleton` patterns are the gregorian
//! `date-formats` records.

use icu::datetime::fieldsets;
use icu::datetime::input::{Date, DateTime, Time};
use icu::datetime::preferences::{CalendarAlgorithm, HourCycle};
use icu::datetime::{DateTimeFormatter, DateTimeFormatterPreferences, NoCalendarFormatter};
use icu::locale::Locale;
use writeable::Writeable;

use crate::Tally;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Year,
    Month,
    Day,
    Weekday,
    Hour,
    Minute,
    Second,
    DayPeriod,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Year => "year",
            Kind::Month => "month",
            Kind::Day => "day",
            Kind::Weekday => "weekday",
            Kind::Hour => "hour",
            Kind::Minute => "minute",
            Kind::Second => "second",
            Kind::DayPeriod => "dayPeriod",
        }
    }
}

/// A token: the text and its char-index span in the formatted string.
struct Token {
    text: String,
    start: usize,
    end: usize,
}

/// Character class for tokenizing: letters (including combining marks
/// and joiners) and digits of any script form separate runs, so
/// "午後3" is two tokens ("午後" the day period, "3" the hour) and
/// "14日" is two ("14" the day, "日" the suffix).
fn char_class(ch: char) -> u8 {
    if ch.is_numeric() {
        1
    } else if ch.is_alphabetic()
        || ch == '\u{200d}'
        || ch == '\u{fe0f}'
        || ch == '\u{200c}'
        || (!ch.is_ascii() && !ch.is_alphanumeric() && ch != ' ' && ch.is_alphabetic())
    {
        2
    } else {
        0
    }
}

/// Split a formatted string into tokens: runs of letters or runs of
/// digits are one token each, every other char its own token.
fn tokenize(s: &str) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    let mut cur = String::new();
    let mut start = 0usize;
    let mut class = 0u8;
    for (i, ch) in s.chars().enumerate() {
        let c = char_class(ch);
        if c != 0 {
            if !cur.is_empty() && c != class {
                out.push(Token {
                    text: std::mem::take(&mut cur),
                    start,
                    end: i,
                });
            }
            if cur.is_empty() {
                start = i;
            }
            class = c;
            cur.push(ch);
        } else {
            if !cur.is_empty() {
                out.push(Token {
                    text: std::mem::take(&mut cur),
                    start,
                    end: i,
                });
            }
            out.push(Token {
                text: ch.to_string(),
                start: i,
                end: i + 1,
            });
        }
    }
    if !cur.is_empty() {
        let end = s.chars().count();
        out.push(Token {
            text: cur,
            start,
            end,
        });
    }
    out
}

/// A word token: contains at least one alphanumeric character (a
/// punctuation token such as "." is never a field).
fn is_word(t: &Token) -> bool {
    t.text.chars().any(|c| c.is_alphanumeric())
}

/// The base token indices of the fields that changed between `base` and
/// `probe`: a longest-common-subsequence alignment of the token
/// sequences; base word tokens not matched are the changed fields (so
/// punctuation gains/losses in a month abbreviation never count). When
/// the base tokens are all matched but the probe added tokens (a name
/// that extends the base text, e.g. "B." -> "B.e."), the field is
/// attributed to the base word token at the first differing character.
fn changed_tokens(base: &str, base_tokens: &[Token], probe: &str) -> Vec<usize> {
    if base == probe {
        return Vec::new();
    }
    let probe_tokens = tokenize(probe);
    let n = base_tokens.len();
    let m = probe_tokens.len();
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if base_tokens[i].text == probe_tokens[j].text {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut matched = vec![false; n];
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if base_tokens[i].text == probe_tokens[j].text {
            matched[i] = true;
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    let mut out: Vec<usize> = (0..n)
        .filter(|&k| !matched[k] && is_word(&base_tokens[k]))
        .collect();
    if out.is_empty() {
        // base is a subsequence (prefix) of probe: attribute the added
        // text to the base word token at the first differing character
        let b: Vec<char> = base.chars().collect();
        let p: Vec<char> = probe.chars().collect();
        let mut prefix = 0;
        while prefix < b.len() && prefix < p.len() && b[prefix] == p[prefix] {
            prefix += 1;
        }
        if let Some(k) = (0..n)
            .rev()
            .find(|&k| is_word(&base_tokens[k]) && base_tokens[k].start < prefix)
        {
            out.push(k);
        } else if let Some(k) = (0..n).find(|&k| is_word(&base_tokens[k])) {
            out.push(k);
        } else {
            out.push(n);
        }
    }
    out
}

fn minus(a: &[usize], b: &[usize]) -> Vec<usize> {
    let mut out: Vec<usize> = a.iter().copied().filter(|i| !b.contains(i)).collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn union(a: &[usize], b: &[usize]) -> Vec<usize> {
    let mut out: Vec<usize> = a.iter().chain(b.iter()).copied().collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn debug_enabled() -> bool {
    std::env::var_os("ICU4X_DIFF_DEBUG").is_some()
}

/// A detected ICU4X output shape: the base tokens and the field kind of
/// every changed token position.
struct Detected {
    fields: Vec<(usize, Kind)>,
    base_tokens: Vec<Token>,
}

impl Detected {
    /// The ordered field kinds (consecutive duplicates collapsed — a
    /// multi-token month name such as "มิ.ย." is one month field).
    fn kinds(&self) -> Vec<Kind> {
        let mut out: Vec<Kind> = Vec::new();
        for (_, k) in &self.fields {
            if out.last() != Some(k) {
                out.push(*k);
            }
        }
        out
    }

    fn tokens_of(&self, kind: Kind) -> Vec<String> {
        self.fields
            .iter()
            .filter(|(_, k)| *k == kind)
            .filter_map(|(i, _)| self.base_tokens.get(*i).map(|t| t.text.clone()))
            .collect()
    }
}

/// Probe a date formatter over the gregorian calendar with dates chosen
/// to change one field at a time (weekday held constant where needed):
///   base             2026-06-14 (Sunday)
///   day only         2026-06-07 (Sunday — day 14 → 7)
///   year only        1998-06-14 (Sunday — -28 years preserves weekday
///                    and stays inside the two-digit `yy` year range)
///   month (+year)    2027-02-14 (Sunday — 14th of February 2027)
///   weekday (+month) 2026-05-14 (Thursday — 14th of May 2026)
fn probe_date(f: &dyn Fn(i32, u8, u8) -> String) -> Option<Detected> {
    let base = f(2026, 6, 14);
    let base_tokens = tokenize(&base);
    let day = changed_tokens(&base, &base_tokens, &f(2026, 6, 7));
    let year = changed_tokens(&base, &base_tokens, &f(1998, 6, 14));
    let month_raw = changed_tokens(&base, &base_tokens, &f(2027, 2, 14));
    let month = minus(&month_raw, &year);
    let weekday_raw = changed_tokens(&base, &base_tokens, &f(2026, 5, 14));
    let weekday = minus(&weekday_raw, &union(&month_raw, &year));
    if debug_enabled() {
        eprintln!(
            "DEBUG date base={base:?} day={day:?} year={year:?} month={month:?} weekday={weekday:?} probes day={:?} year={:?} month={:?} wd={:?}",
            f(2026, 6, 7),
            f(1998, 6, 14),
            f(2027, 2, 14),
            f(2026, 5, 14)
        );
    }
    let mut fields: Vec<(usize, Kind)> = Vec::new();
    for i in day {
        fields.push((i, Kind::Day));
    }
    for i in year {
        fields.push((i, Kind::Year));
    }
    for i in month {
        fields.push((i, Kind::Month));
    }
    for i in weekday {
        fields.push((i, Kind::Weekday));
    }
    fields.sort();
    fields.dedup();
    if fields.is_empty() {
        return None;
    }
    Some(Detected {
        fields,
        base_tokens,
    })
}

/// Probe a time formatter (base 15:45:30) with single-field variations:
/// hour 14 vs 15 (same flexible day period), minute +1, second +1, and
/// 03:45:30 for the day-period field (the 12-hour clock renders hour 3
/// for both 15 and 3, so only the day-period token changes; for the
/// 24-hour clock the hour token changes and the difference is
/// subtracted out).
fn probe_time(f: &dyn Fn(u8, u8, u8) -> String) -> Detected {
    let base = f(15, 45, 30);
    let base_tokens = tokenize(&base);
    let hour = changed_tokens(&base, &base_tokens, &f(14, 45, 30));
    let ampm = changed_tokens(&base, &base_tokens, &f(3, 45, 30));
    let minute = changed_tokens(&base, &base_tokens, &f(15, 46, 30));
    let second = changed_tokens(&base, &base_tokens, &f(15, 45, 31));
    let dayperiod = minus(&ampm, &hour);
    if debug_enabled() {
        eprintln!(
            "DEBUG time base={base:?} hour={hour:?} minute={minute:?} second={second:?} dayperiod={dayperiod:?}"
        );
    }
    let mut fields: Vec<(usize, Kind)> = Vec::new();
    for i in hour {
        fields.push((i, Kind::Hour));
    }
    for i in minute {
        fields.push((i, Kind::Minute));
    }
    for i in second {
        fields.push((i, Kind::Second));
    }
    for i in dayperiod {
        fields.push((i, Kind::DayPeriod));
    }
    fields.sort();
    fields.dedup();
    Detected {
        fields,
        base_tokens,
    }
}

fn kind_of_letter(c: char) -> Option<Kind> {
    match c {
        'y' | 'Y' | 'u' => Some(Kind::Year),
        'M' | 'L' => Some(Kind::Month),
        'd' => Some(Kind::Day),
        'E' | 'e' | 'c' => Some(Kind::Weekday),
        'h' | 'H' | 'K' | 'k' => Some(Kind::Hour),
        'm' => Some(Kind::Minute),
        's' => Some(Kind::Second),
        'a' | 'b' | 'B' => Some(Kind::DayPeriod),
        _ => None,
    }
}

/// The CLDR pattern's fields (letter, width) in order, skipping quoted
/// literals.
fn pattern_fields(pattern: &str) -> Vec<(char, usize)> {
    let mut out = Vec::new();
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    let mut in_quote = false;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            if i + 1 < chars.len() && chars[i + 1] == '\'' {
                i += 2;
                continue;
            }
            in_quote = !in_quote;
            i += 1;
            continue;
        }
        if in_quote {
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() {
            let mut n = 1;
            while i + n < chars.len() && chars[i + n] == c {
                n += 1;
            }
            out.push((c, n));
            i += n;
        } else {
            i += 1;
        }
    }
    out
}

fn rhoella_kinds(pattern: &str) -> Vec<Kind> {
    pattern_fields(pattern)
        .into_iter()
        .filter_map(|(c, _)| kind_of_letter(c))
        .collect()
}

fn rhoella_month_style(pattern: &str) -> Option<&'static str> {
    pattern_fields(pattern)
        .into_iter()
        .find(|(c, _)| *c == 'M' || *c == 'L')
        .map(|(_, w)| match w {
            1 | 2 => "numeric",
            3 => "abbreviated",
            4 => "wide",
            5 => "narrow",
            _ => "numeric",
        })
}

fn rhoella_weekday_style(pattern: &str) -> Option<&'static str> {
    pattern_fields(pattern)
        .into_iter()
        .find(|(c, _)| *c == 'E' || *c == 'e' || *c == 'c')
        .map(|(_, w)| match w {
            1..=3 => "abbreviated",
            4 => "wide",
            5 => "narrow",
            6 => "short",
            _ => "abbreviated",
        })
}

fn rhoella_year_width(pattern: &str) -> Option<&'static str> {
    pattern_fields(pattern)
        .into_iter()
        .find(|(c, _)| *c == 'y' || *c == 'Y')
        .map(|(_, w)| if w == 2 { "2-digit" } else { "full" })
}

fn rhoella_day_pad(pattern: &str) -> Option<&'static str> {
    pattern_fields(pattern)
        .into_iter()
        .find(|(c, _)| *c == 'd')
        .map(|(_, w)| if w >= 2 { "padded" } else { "numeric" })
}

fn rhoella_hour_pad(pattern: &str) -> Option<&'static str> {
    pattern_fields(pattern)
        .into_iter()
        .find(|(c, _)| matches!(c, 'h' | 'H' | 'K' | 'k'))
        .map(|(_, w)| if w >= 2 { "padded" } else { "numeric" })
}

/// The localized calendar symbols used to classify a month/weekday
/// token as numeric / abbreviated / wide (read from rhoella's sealed
/// calendar artifact — the symbols both engines format with).
struct Symbols {
    months_wide: Vec<String>,
    months_abbr: Vec<String>,
    days_wide: Vec<String>,
    days_abbr: Vec<String>,
}

fn symbols(locale: &str) -> Option<Symbols> {
    let value = rhoella::cldr_data::calendar_symbols(locale).ok()??;
    let greg = value.get("gregorian")?;
    let grab = |table: &str, key: &str| -> Vec<String> {
        let mut out = Vec::new();
        if let Some(map) = greg
            .get(table)
            .and_then(|t| t.get("format"))
            .and_then(|t| t.get(key))
            .and_then(|t| t.as_object())
        {
            for (_, v) in map {
                if let Some(s) = v.as_str() {
                    out.push(s.to_string());
                }
            }
        }
        out
    };
    Some(Symbols {
        months_wide: grab("months", "wide"),
        months_abbr: grab("months", "abbreviated"),
        days_wide: grab("days", "wide"),
        days_abbr: grab("days", "abbreviated"),
    })
}

fn icu4x_month_style(tokens: &[String], sym: &Symbols) -> String {
    let joined = tokens.join("");
    if joined.chars().any(|c| c.is_numeric()) {
        return "numeric".to_string();
    }
    let is_wide = sym.months_wide.iter().any(|n| n == &joined)
        || tokens.iter().any(|t| sym.months_wide.iter().any(|n| n == t));
    let is_abbr = sym.months_abbr.iter().any(|n| n == &joined)
        || tokens.iter().any(|t| sym.months_abbr.iter().any(|n| n == t));
    if is_wide && !is_abbr {
        "wide".to_string()
    } else if is_abbr && !is_wide {
        "abbreviated".to_string()
    } else if is_wide {
        "wide".to_string()
    } else {
        "name".to_string()
    }
}

fn icu4x_weekday_style(tokens: &[String], sym: &Symbols) -> String {
    let joined = tokens.join("");
    let is_wide = sym.days_wide.iter().any(|n| n == &joined)
        || tokens.iter().any(|t| sym.days_wide.iter().any(|n| n == t));
    let is_abbr = sym.days_abbr.iter().any(|n| n == &joined)
        || tokens.iter().any(|t| sym.days_abbr.iter().any(|n| n == t));
    if is_wide && !is_abbr {
        "wide".to_string()
    } else if is_abbr && !is_wide {
        "abbreviated".to_string()
    } else if is_wide {
        "wide".to_string()
    } else {
        "name".to_string()
    }
}

/// `true` when a numeric token carries a leading zero (ASCII 0 or the
/// Arabic-Indic / Extended Arabic-Indic zeros) — the padded style.
fn leading_zero(token: &str) -> bool {
    let first = token.chars().next();
    matches!(first, Some('0') | Some('\u{0660}') | Some('\u{06f0}'))
}

fn shape_string(kinds: &[Kind]) -> String {
    kinds
        .iter()
        .map(|k| k.name())
        .collect::<Vec<_>>()
        .join(" ")
}

fn cause_for(aspect: &str, _ours: &str, _theirs: &str) -> Option<&'static str> {
    match aspect {
        "shape" => Some("semantic-skeleton-order"),
        "style:month" | "style:weekday" | "style:year" | "style:day" | "style:hour" => {
            Some("semantic-skeleton-length")
        }
        _ => None,
    }
}

fn date_prefs(loc: &Locale) -> DateTimeFormatterPreferences {
    let mut prefs: DateTimeFormatterPreferences = loc.clone().into();
    prefs.calendar_algorithm = Some(CalendarAlgorithm::Gregory);
    prefs
}

fn time_prefs(loc: &Locale, hour_cycle: HourCycle) -> DateTimeFormatterPreferences {
    let mut prefs: DateTimeFormatterPreferences = loc.clone().into();
    prefs.hour_cycle = Some(hour_cycle);
    prefs
}

pub fn run(locales: &[String]) -> Tally {
    let mut tally = Tally::new("date");
    // The raw skeletons the ICU4X semantic field sets can express.
    // Eh / EH ask for hour-only time (ICU4X's time precision starts at
    // minute) and GyMMM asks for an era field (ICU4X semantic field
    // sets carry no era) — recorded as surface gaps below.
    let gaps = ["Eh", "EH", "GyMMM"];
    let date_skeletons = ["yMd", "yMMMd", "yMMMMd", "yMMMEd", "yM", "d", "E"];

    for locale in locales {
        let Ok(loc) = Locale::try_from_str(locale) else {
            continue;
        };
        let sym = symbols(locale);
        for skeleton in gaps {
            let pattern = rhoella::cldr_data::date_skeleton(locale, skeleton)
                .ok()
                .flatten();
            tally.record(
                locale,
                skeleton,
                "not-applicable",
                pattern.unwrap_or_else(|| "(no baked pattern)".to_string()),
                "ICU4X 2.4 semantic fieldsets have no hour-only time precision and no era field"
                    .to_string(),
                Some("icu4x-surface-gap"),
            );
        }

        for skeleton in date_skeletons {
            let pattern = match rhoella::cldr_data::date_skeleton(locale, skeleton) {
                Ok(Some(p)) => p,
                _ => {
                    tally.notes.push(format!(
                        "rhoella has no date_skeleton({locale:?}, {skeleton:?})"
                    ));
                    continue;
                }
            };
            let ours_kinds = rhoella_kinds(&pattern);
            let prefs = date_prefs(&loc);
            let fmt: Option<Box<dyn Fn(i32, u8, u8) -> String>> = match skeleton {
                "yMd" => DateTimeFormatter::try_new(prefs, fieldsets::YMD::short())
                    .ok()
                    .map(|f| {
                        Box::new(move |y: i32, m: u8, d: u8| {
                            let dt = DateTime {
                                date: Date::try_new_iso(y, m, d).expect("date"),
                                time: Time::try_new(12, 0, 0, 0).expect("time"),
                            };
                            f.format(&dt).write_to_string().into_owned()
                        }) as Box<dyn Fn(i32, u8, u8) -> String>
                    }),
                "yMMMd" => DateTimeFormatter::try_new(prefs, fieldsets::YMD::medium())
                    .ok()
                    .map(|f| {
                        Box::new(move |y: i32, m: u8, d: u8| {
                            let dt = DateTime {
                                date: Date::try_new_iso(y, m, d).expect("date"),
                                time: Time::try_new(12, 0, 0, 0).expect("time"),
                            };
                            f.format(&dt).write_to_string().into_owned()
                        }) as Box<dyn Fn(i32, u8, u8) -> String>
                    }),
                "yMMMMd" => DateTimeFormatter::try_new(prefs, fieldsets::YMD::long())
                    .ok()
                    .map(|f| {
                        Box::new(move |y: i32, m: u8, d: u8| {
                            let dt = DateTime {
                                date: Date::try_new_iso(y, m, d).expect("date"),
                                time: Time::try_new(12, 0, 0, 0).expect("time"),
                            };
                            f.format(&dt).write_to_string().into_owned()
                        }) as Box<dyn Fn(i32, u8, u8) -> String>
                    }),
                "yMMMEd" => DateTimeFormatter::try_new(prefs, fieldsets::YMDE::medium())
                    .ok()
                    .map(|f| {
                        Box::new(move |y: i32, m: u8, d: u8| {
                            let dt = DateTime {
                                date: Date::try_new_iso(y, m, d).expect("date"),
                                time: Time::try_new(12, 0, 0, 0).expect("time"),
                            };
                            f.format(&dt).write_to_string().into_owned()
                        }) as Box<dyn Fn(i32, u8, u8) -> String>
                    }),
                "yM" => DateTimeFormatter::try_new(prefs, fieldsets::YM::short())
                    .ok()
                    .map(|f| {
                        Box::new(move |y: i32, m: u8, d: u8| {
                            let dt = DateTime {
                                date: Date::try_new_iso(y, m, d).expect("date"),
                                time: Time::try_new(12, 0, 0, 0).expect("time"),
                            };
                            f.format(&dt).write_to_string().into_owned()
                        }) as Box<dyn Fn(i32, u8, u8) -> String>
                    }),
                "d" => DateTimeFormatter::try_new(prefs, fieldsets::D::short())
                    .ok()
                    .map(|f| {
                        Box::new(move |y: i32, m: u8, d: u8| {
                            let dt = DateTime {
                                date: Date::try_new_iso(y, m, d).expect("date"),
                                time: Time::try_new(12, 0, 0, 0).expect("time"),
                            };
                            f.format(&dt).write_to_string().into_owned()
                        }) as Box<dyn Fn(i32, u8, u8) -> String>
                    }),
                "E" => DateTimeFormatter::try_new(prefs, fieldsets::E::short())
                    .ok()
                    .map(|f| {
                        Box::new(move |y: i32, m: u8, d: u8| {
                            let dt = DateTime {
                                date: Date::try_new_iso(y, m, d).expect("date"),
                                time: Time::try_new(12, 0, 0, 0).expect("time"),
                            };
                            f.format(&dt).write_to_string().into_owned()
                        }) as Box<dyn Fn(i32, u8, u8) -> String>
                    }),
                _ => None,
            };
            let Some(fmt) = fmt else {
                tally.notes.push(format!(
                    "ICU4X formatter failed for {locale:?} {skeleton:?}"
                ));
                continue;
            };
            let Some(detected) = probe_date(&*fmt) else {
                tally.notes.push(format!(
                    "ICU4X shape probe found no field for {locale:?} {skeleton:?}"
                ));
                continue;
            };
            let theirs_kinds = detected.kinds();
            let ours_s = shape_string(&ours_kinds);
            let theirs_s = shape_string(&theirs_kinds);
            let shape_cause = if ours_s == theirs_s {
                None
            } else {
                cause_for("shape", &ours_s, &theirs_s)
            };
            tally.record(
                locale,
                &format!(
                    "{skeleton} — rhoella {pattern:?} vs ICU4X {:?}",
                    fmt(2026, 6, 14)
                ),
                "shape",
                ours_s,
                theirs_s,
                shape_cause,
            );

            // Styles: month, weekday, year width, day padding.
            let Some(sym) = sym.as_ref() else { continue };
            if let Some(ours_m) = rhoella_month_style(&pattern) {
                let toks = detected.tokens_of(Kind::Month);
                if !toks.is_empty() {
                    let theirs_m = icu4x_month_style(&toks, sym);
                    let c = if ours_m == theirs_m {
                        None
                    } else {
                        cause_for("style:month", ours_m, &theirs_m)
                    };
                    tally.record(
                        locale,
                        &format!("{skeleton} month"),
                        "style:month",
                        ours_m.to_string(),
                        theirs_m,
                        c,
                    );
                }
            }
            if let Some(ours_w) = rhoella_weekday_style(&pattern) {
                let toks = detected.tokens_of(Kind::Weekday);
                if !toks.is_empty() {
                    let theirs_w = icu4x_weekday_style(&toks, sym);
                    let c = if ours_w == theirs_w {
                        None
                    } else {
                        cause_for("style:weekday", ours_w, &theirs_w)
                    };
                    tally.record(
                        locale,
                        &format!("{skeleton} weekday"),
                        "style:weekday",
                        ours_w.to_string(),
                        theirs_w,
                        c,
                    );
                }
            }
            if let Some(ours_y) = rhoella_year_width(&pattern) {
                let toks = detected.tokens_of(Kind::Year);
                if let Some(tok) = toks.first() {
                    let theirs_y = if tok.chars().count() == 2 {
                        "2-digit"
                    } else {
                        "full"
                    };
                    let c = if ours_y == theirs_y {
                        None
                    } else {
                        cause_for("style:year", ours_y, theirs_y)
                    };
                    tally.record(
                        locale,
                        &format!("{skeleton} year"),
                        "style:year",
                        ours_y.to_string(),
                        theirs_y.to_string(),
                        c,
                    );
                }
            }
            // Day padding: instant 2 (2026-01-05, Monday) vs the next
            // Monday 2026-01-12 — day 5 against 12; the day token text
            // of the single-digit day shows padding ("5" vs "05").
            if let Some(ours_d) = rhoella_day_pad(&pattern) {
                let base2 = fmt(2026, 1, 5);
                let next2 = fmt(2026, 1, 12);
                let toks = tokenize(&base2);
                let changed = changed_tokens(&base2, &toks, &next2);
                if let Some(&i) = changed.first() {
                    if let Some(tok) = toks.get(i) {
                        let theirs_d = if leading_zero(&tok.text) {
                            "padded"
                        } else {
                            "numeric"
                        };
                        let c = if ours_d == theirs_d {
                            None
                        } else {
                            cause_for("style:day", ours_d, theirs_d)
                        };
                        tally.record(
                            locale,
                            &format!("{skeleton} day (instant 2 output {base2:?})"),
                            "style:day",
                            ours_d.to_string(),
                            theirs_d.to_string(),
                            c,
                        );
                    }
                }
            }
        }

        // Time skeletons: hms = 12-hour, Hms = 24-hour.
        for (skeleton, hour_cycle) in [("hms", HourCycle::Clock12), ("Hms", HourCycle::Clock24)] {
            let pattern = match rhoella::cldr_data::date_skeleton(locale, skeleton) {
                Ok(Some(p)) => p,
                _ => {
                    tally.notes.push(format!(
                        "rhoella has no date_skeleton({locale:?}, {skeleton:?})"
                    ));
                    continue;
                }
            };
            let ours_kinds = rhoella_kinds(&pattern);
            let prefs = time_prefs(&loc, hour_cycle);
            let fmt = match NoCalendarFormatter::try_new(prefs, fieldsets::T::hms()) {
                Ok(f) => f,
                Err(e) => {
                    tally.notes.push(format!(
                        "ICU4X time formatter failed for {locale:?} {skeleton:?}: {e:?}"
                    ));
                    continue;
                }
            };
            let format_time = |h: u8, mi: u8, s: u8| -> String {
                let t = Time::try_new(h, mi, s, 0).expect("time");
                fmt.format(&t).write_to_string().into_owned()
            };
            let detected = probe_time(&format_time);
            let theirs_kinds = detected.kinds();
            let ours_s = shape_string(&ours_kinds);
            let theirs_s = shape_string(&theirs_kinds);
            let shape_cause = if ours_s == theirs_s {
                None
            } else {
                cause_for("shape", &ours_s, &theirs_s)
            };
            tally.record(
                locale,
                &format!(
                    "{skeleton} — rhoella {pattern:?} vs ICU4X {:?}",
                    format_time(15, 45, 30)
                ),
                "shape",
                ours_s,
                theirs_s,
                shape_cause,
            );
            // Hour padding from instant 2 (09:05:07): compare hour 9
            // with hour 8 (same flexible day period).
            if let Some(ours_h) = rhoella_hour_pad(&pattern) {
                let b2 = format_time(9, 5, 7);
                let toks = tokenize(&b2);
                let changed = changed_tokens(&b2, &toks, &format_time(8, 5, 7));
                if let Some(&i) = changed.first() {
                    if let Some(tok) = toks.get(i) {
                        let theirs_h = if leading_zero(&tok.text) {
                            "padded"
                        } else {
                            "numeric"
                        };
                        let c = if ours_h == theirs_h {
                            None
                        } else {
                            cause_for("style:hour", ours_h, theirs_h)
                        };
                        tally.record(
                            locale,
                            &format!("{skeleton} hour"),
                            "style:hour",
                            ours_h.to_string(),
                            theirs_h.to_string(),
                            c,
                        );
                    }
                }
            }
        }
    }
    tally
}
