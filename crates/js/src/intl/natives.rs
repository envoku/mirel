//! `Intl`'s natives (D63; engine-neutral since J5.5a): the table of the
//! functions the bootstrap's `Intl` classes call, each reading its
//! arguments through [`Args`] and answering with an [`Answer`], as
//! `crate::natives` has the DOM's. Every engine's backend installs the
//! same table over a [`Cache`] of its realm's (QuickJS-ng's) or agent's
//! (MirelJS's), so an engine computes `Intl` as the other does.

use super::{
    Cache, calendars_of, canonical, collations_of, compare, date_time_info, format_date_time,
    format_date_time_range, format_number, format_number_range, hour_cycle_of, likely, locale_with,
    names, number_of, numbering_system_of, plural, plural_categories, plural_range, resolve,
    supported, text, text_direction, week_info, zone,
};
use crate::Answer;
use crate::natives::{ArgError, Args};

/// What an `Intl` native throws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IntlError {
    /// Its arguments were not the bootstrap's, as the DOM's natives say.
    Arg(ArgError),
    /// A `RangeError` with this message.
    Range(String),
}

impl From<ArgError> for IntlError {
    fn from(error: ArgError) -> Self {
        IntlError::Arg(error)
    }
}

/// A native of the table: its answer to the arguments, the formatters it
/// makes kept in the cache.
pub(crate) type IntlNative = fn(&Args<'_>, &mut Cache) -> Result<Answer, IntlError>;

/// The `RangeError`'s message of a date that is not one.
const INVALID_TIME: &str = "Invalid time value";

/// The table: each native by the name the bootstrap calls it by.
pub(crate) const INTL_NATIVES: &[(&str, IntlNative)] = &[
    ("intlCanonical", |args, _| {
        canonical(args.strings(0)?)
            .map(Answer::Strings)
            .map_err(IntlError::Range)
    }),
    ("intlResolve", |args, _| {
        Ok(Answer::Strings(resolve(args.strings(0)?, args.strings(1)?)))
    }),
    ("intlSupported", |args, _| {
        Ok(Answer::Strings(supported(args.strings(0)?)))
    }),
    ("intlLocale", |args, _| {
        locale_with(&args.string(0)?, &args.strings(1)?)
            .map(Answer::Strings)
            .map_err(IntlError::Range)
    }),
    ("intlLikely", |args, _| {
        likely(&args.string(0)?, args.bool(1))
            .map(Answer::String)
            .map_err(IntlError::Range)
    }),
    ("intlNumber", |args, cache| {
        let x = number_arg(args, 3)?;
        let (tag, codes, unit) = (args.string(0)?, codes(args, 1)?, args.string(2)?);
        Ok(Answer::Strings(
            format_number(cache, &tag, &codes, &unit, x).unwrap_or_default(),
        ))
    }),
    ("intlNumberingSystem", |args, cache| {
        Ok(Answer::String(numbering_system_of(cache, &args.string(0)?)))
    }),
    ("intlPlural", |args, cache| {
        let (tag, codes) = (args.string(0)?, codes(args, 2)?);
        Ok(Answer::String(plural(
            cache,
            &tag,
            args.bool(1),
            &codes,
            args.number(3),
        )))
    }),
    ("intlPluralCategories", |args, cache| {
        Ok(Answer::Strings(plural_categories(
            cache,
            &args.string(0)?,
            args.bool(1),
        )))
    }),
    ("intlCompare", |args, cache| {
        let (tag, codes) = (args.string(0)?, codes(args, 1)?);
        let (x, y) = (args.string(2)?, args.string(3)?);
        Ok(Answer::Number(f64::from(compare(
            cache, &tag, &codes, &x, &y,
        ))))
    }),
    ("intlDateTime", |args, cache| {
        let (tag, codes, zone) = (args.string(0)?, codes(args, 1)?, args.string(2)?);
        format_date_time(cache, &tag, &codes, &zone, args.number(3), args.number(4))
            .map(Answer::Strings)
            .ok_or_else(|| IntlError::Range(INVALID_TIME.to_owned()))
    }),
    ("intlDateTimeInfo", |args, cache| {
        let (tag, codes) = (args.string(0)?, codes(args, 1)?);
        Ok(Answer::Strings(date_time_info(cache, &tag, &codes)))
    }),
    ("intlNumberRange", |args, cache| {
        let (x, y) = (number_arg(args, 3)?, number_arg(args, 4)?);
        let (tag, codes, unit) = (args.string(0)?, codes(args, 1)?, args.string(2)?);
        Ok(Answer::Strings(
            format_number_range(cache, &tag, &codes, &unit, x, y).unwrap_or_default(),
        ))
    }),
    ("intlDateTimeRange", |args, cache| {
        let (tag, codes, zone) = (args.string(0)?, codes(args, 1)?, args.string(2)?);
        let (x, y) = (args.numbers(3)?, args.numbers(4)?);
        let at = |v: &[f64], i: usize| v.get(i).copied().unwrap_or(f64::NAN);
        format_date_time_range(
            cache,
            &tag,
            &codes,
            &zone,
            at(&x, 0),
            at(&x, 1),
            at(&y, 0),
            at(&y, 1),
        )
        .map(Answer::Strings)
        .ok_or_else(|| IntlError::Range(INVALID_TIME.to_owned()))
    }),
    ("intlPluralRange", |args, cache| {
        let (tag, codes) = (args.string(0)?, codes(args, 2)?);
        Ok(Answer::String(plural_range(
            cache,
            &tag,
            args.bool(1),
            &codes,
            args.number(3),
            args.number(4),
        )))
    }),
    ("intlHourCycle", |args, _| {
        Ok(Answer::String(hour_cycle_of(&args.string(0)?).to_owned()))
    }),
    ("intlWeekInfo", |args, _| {
        Ok(Answer::Numbers(
            week_info(&args.string(0)?)
                .into_iter()
                .map(f64::from)
                .collect(),
        ))
    }),
    ("intlTextDirection", |args, _| {
        Ok(Answer::String(text_direction(&args.string(0)?).to_owned()))
    }),
    ("intlCalendars", |args, _| {
        Ok(Answer::Strings(calendars_of(&args.string(0)?)))
    }),
    ("intlCollations", |args, _| {
        Ok(Answer::Strings(collations_of(&args.string(0)?)))
    }),
    ("intlSystemZone", |_, _| {
        Ok(Answer::String(zone::system_zone().to_owned()))
    }),
    ("intlTimeZone", |args, _| {
        Ok(Answer::String(
            zone::zone_named(&args.string(0)?)
                .map(|(_, name)| name.to_owned())
                .unwrap_or_default(),
        ))
    }),
    ("intlZoneOffset", |args, _| {
        let offset = zone::offset_at(&args.string(0)?, args.number(1));
        Ok(Answer::Number(
            offset.map_or(f64::NAN, |seconds| f64::from(seconds) / 60.0),
        ))
    }),
    ("intlTimeZones", |args, _| {
        Ok(Answer::Strings(zone::zones_of(&args.string(0)?)))
    }),
    ("intlSegment", |args, _| {
        Ok(Answer::Numbers(text::segment(
            &args.string(0)?,
            &args.string(1)?,
        )))
    }),
    ("intlUnitList", |args, _| {
        let (tag, width, items) = (args.string(0)?, args.string(1)?, args.strings(2)?);
        Ok(Answer::Strings(text::unit_list(&tag, &width, &items)))
    }),
    ("intlDisplayName", |args, _| {
        let (tag, kind, style) = (args.string(0)?, args.string(1)?, args.string(2)?);
        let code = args.string(5)?;
        Ok(Answer::String(names::display_name(
            &tag,
            &kind,
            &style,
            args.bool(3),
            args.bool(4),
            &code,
        )))
    }),
];

/// A formatter's options as the bootstrap codes them: small whole
/// numbers.
fn codes(args: &Args<'_>, i: usize) -> Result<Vec<i32>, ArgError> {
    Ok(args.numbers(i)?.into_iter().map(|n| n as i32).collect())
}

/// A number to format: a number, or a string of its digits (a BigInt's,
/// or a string the page gave).
fn number_arg(args: &Args<'_>, i: usize) -> Result<super::Num, ArgError> {
    let text = if args.is_string(i) {
        Some(args.string(i)?)
    } else {
        None
    };
    Ok(number_of(args.maybe_number(i), text.as_deref()))
}
