//! Exact runtime arithmetic for Integer, Decimal, and Money values.
//!
//! Integer and Money are `i64` (Money in the currency's minor unit). Decimal is
//! an exact `i128` mantissa with a base-10 scale. Every operation is checked:
//! overflow, division by zero, and mixed currencies are errors, never silent
//! wrap-around or rounding. Division only exists with an explicit rounding mode.

use std::cmp::Ordering;

use crate::ast::RoundingMode as Rounding;
use crate::simulate::Value;

/// Days since 1970-01-01 for a proleptic Gregorian date in years 1..=9999,
/// or `None` when the date does not exist.
pub(crate) fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i32> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || day < 1 {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = [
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
    if day > month_days[(month - 1) as usize] {
        return None;
    }
    // Howard Hinnant's days_from_civil.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    i32::try_from(era * 146_097 + doe - 719_468).ok()
}

/// `(year, month, day)` for days since 1970-01-01.
pub(crate) fn civil_from_days(days: i32) -> (i64, i64, i64) {
    let z = i64::from(days) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Keeps a computed date inside the supported years 1..=9999.
pub(crate) fn checked_date(days: i64) -> Result<Value, String> {
    let min = i64::from(days_from_civil(1, 1, 1).expect("valid"));
    let max = i64::from(days_from_civil(9999, 12, 31).expect("valid"));
    if (min..=max).contains(&days) {
        Ok(Value::Date(days as i32))
    } else {
        Err("date is outside years 1..=9999".to_owned())
    }
}

/// Largest Decimal scale kept by exact multiplication.
const MAX_DECIMAL_SCALE: u32 = 36;

/// `numerator / denominator` rounded by `mode`; `None` on a zero divisor or
/// overflow. `HalfUp` rounds ties away from zero.
pub(crate) fn divide(numerator: i128, denominator: i128, mode: Rounding) -> Option<i128> {
    if denominator == 0 {
        return None;
    }
    let quotient = numerator.checked_div(denominator)?;
    let remainder = numerator.checked_rem(denominator)?;
    if remainder == 0 {
        return Some(quotient);
    }
    // Sign of the exact quotient; the remainder is non-zero here.
    let positive = (numerator < 0) == (denominator < 0);
    let step = if positive { 1 } else { -1 };
    let twice = remainder.unsigned_abs().checked_mul(2)?;
    let divisor = denominator.unsigned_abs();
    let adjust = match mode {
        Rounding::Trunc => false,
        Rounding::Floor => !positive,
        Rounding::Ceil => positive,
        Rounding::HalfUp => twice >= divisor,
        Rounding::HalfEven => twice > divisor || (twice == divisor && quotient % 2 != 0),
    };
    if adjust {
        quotient.checked_add(step)
    } else {
        Some(quotient)
    }
}

pub(crate) fn pow10(exponent: u32) -> Option<i128> {
    10i128.checked_pow(exponent)
}

/// Exact `(mantissa, scale)` of a numeric value, plus its currency for Money.
fn rational(value: &Value) -> Option<(i128, u32, Option<&str>)> {
    match value {
        Value::Integer(value) => Some((i128::from(*value), 0, None)),
        Value::Decimal { mantissa, scale } => Some((*mantissa, *scale, None)),
        Value::Money { currency, minor } => Some((i128::from(*minor), 0, Some(currency))),
        Value::Boolean(_)
        | Value::Enum { .. }
        | Value::Date(_)
        | Value::String(_)
        | Value::List { .. } => None,
    }
}

fn rescale(mantissa: i128, from: u32, to: u32) -> Result<i128, String> {
    pow10(to - from)
        .and_then(|factor| mantissa.checked_mul(factor))
        .ok_or_else(overflow)
}

fn overflow() -> String {
    "arithmetic overflow".to_owned()
}

fn not_numeric() -> String {
    "arithmetic requires Integer, Decimal, or Money values".to_owned()
}

fn mixed(left: &str, right: &str) -> String {
    format!("cannot mix currencies {left} and {right}")
}

fn narrow(value: i128) -> Result<i64, String> {
    i64::try_from(value).map_err(|_| overflow())
}

/// The shared currency of two operands, rejecting a mix of currencies.
fn currency_of<'a>(
    left: Option<&'a str>,
    right: Option<&'a str>,
) -> Result<Option<&'a str>, String> {
    match (left, right) {
        (Some(left), Some(right)) if left != right => Err(mixed(left, right)),
        (Some(currency), _) | (_, Some(currency)) => Ok(Some(currency)),
        (None, None) => Ok(None),
    }
}

fn is_decimal(value: &Value) -> bool {
    matches!(value, Value::Decimal { .. })
}

/// Builds the result type of `+`, `-`, `min`, or `max` from exact parts.
fn same_type_result(
    mantissa: i128,
    scale: u32,
    currency: Option<&str>,
    decimal: bool,
) -> Result<Value, String> {
    if decimal {
        return Ok(Value::Decimal { mantissa, scale });
    }
    let value = narrow(mantissa)?;
    Ok(match currency {
        Some(currency) => Value::Money {
            currency: currency.to_owned(),
            minor: value,
        },
        None => Value::Integer(value),
    })
}

pub(crate) fn add(left: &Value, right: &Value, subtract: bool) -> Result<Value, String> {
    let (lm, ls, lc) = rational(left).ok_or_else(not_numeric)?;
    let (rm, rs, rc) = rational(right).ok_or_else(not_numeric)?;
    let currency = currency_of(lc, rc)?;
    let decimal = is_decimal(left) || is_decimal(right);
    if decimal && currency.is_some() {
        return Err("Money cannot be combined with Decimal".to_owned());
    }
    let scale = ls.max(rs);
    let lm = rescale(lm, ls, scale)?;
    let rm = rescale(rm, rs, scale)?;
    let result = if subtract {
        lm.checked_sub(rm)
    } else {
        lm.checked_add(rm)
    }
    .ok_or_else(overflow)?;
    same_type_result(result, scale, currency, decimal)
}

pub(crate) fn multiply(left: &Value, right: &Value) -> Result<Value, String> {
    let (lm, ls, lc) = rational(left).ok_or_else(not_numeric)?;
    let (rm, rs, rc) = rational(right).ok_or_else(not_numeric)?;
    if lc.is_some() && rc.is_some() {
        return Err("cannot multiply two Money values".to_owned());
    }
    let currency = lc.or(rc);
    let decimal = is_decimal(left) || is_decimal(right);
    if decimal && currency.is_some() {
        return Err("Money scales only by Integer; use div_* for fractional rates".to_owned());
    }
    let scale = ls + rs;
    if scale > MAX_DECIMAL_SCALE {
        return Err("Decimal precision overflow".to_owned());
    }
    let result = lm.checked_mul(rm).ok_or_else(overflow)?;
    same_type_result(result, scale, currency, decimal)
}

pub(crate) fn negate(value: &Value) -> Result<Value, String> {
    match value {
        Value::Integer(value) => value.checked_neg().map(Value::Integer).ok_or_else(overflow),
        Value::Decimal { mantissa, scale } => Ok(Value::Decimal {
            mantissa: mantissa.checked_neg().ok_or_else(overflow)?,
            scale: *scale,
        }),
        Value::Money { currency, minor } => Ok(Value::Money {
            currency: currency.clone(),
            minor: minor.checked_neg().ok_or_else(overflow)?,
        }),
        Value::Boolean(_)
        | Value::Enum { .. }
        | Value::Date(_)
        | Value::String(_)
        | Value::List { .. } => Err(not_numeric()),
    }
}

/// Exact ordering of two numeric values. An Integer compares with Money as an
/// amount in the same currency's minor unit.
pub(crate) fn compare(left: &Value, right: &Value) -> Result<Ordering, String> {
    let (lm, ls, lc) = rational(left).ok_or_else(not_numeric)?;
    let (rm, rs, rc) = rational(right).ok_or_else(not_numeric)?;
    currency_of(lc, rc)?;
    let scale = ls.max(rs);
    Ok(rescale(lm, ls, scale)?.cmp(&rescale(rm, rs, scale)?))
}

pub(crate) fn is_numeric(value: &Value) -> bool {
    rational(value).is_some()
}

pub(crate) fn minimum_or_maximum(
    left: &Value,
    right: &Value,
    maximum: bool,
) -> Result<Value, String> {
    let ordering = compare(left, right)?;
    let pick_right = if maximum {
        ordering == Ordering::Less
    } else {
        ordering == Ordering::Greater
    };
    // Re-express the chosen value in the shared result type.
    let (chosen, other) = if pick_right {
        (right, left)
    } else {
        (left, right)
    };
    let zero = add(other, other, true)?;
    add(chosen, &zero, false)
}

/// `prorate_*(amount, part, whole)`: `amount * part / whole` computed exactly
/// and rounded once. `part` and `whole` must share a currency when they are
/// Money; the result keeps `amount`'s Integer or Money type.
pub(crate) fn prorate_values(
    amount: &Value,
    part: &Value,
    whole: &Value,
    mode: Rounding,
) -> Result<Value, String> {
    let (am, scale, ac) = rational(amount).ok_or_else(not_numeric)?;
    if scale != 0 {
        return Err("prorate amount must be Integer or Money".to_owned());
    }
    let (pm, ps, pc) = rational(part).ok_or_else(not_numeric)?;
    let (wm, ws, wc) = rational(whole).ok_or_else(not_numeric)?;
    if pc.is_some() != wc.is_some() {
        return Err("prorate part and whole must both be Money or both be numbers".to_owned());
    }
    currency_of(pc, wc)?;
    if wm == 0 {
        return Err("division by zero".to_owned());
    }
    let n = am
        .checked_mul(pm)
        .and_then(|value| value.checked_mul(pow10(ws)?))
        .ok_or_else(overflow)?;
    let d = wm
        .checked_mul(pow10(ps).ok_or_else(overflow)?)
        .ok_or_else(overflow)?;
    let quotient = narrow(divide(n, d, mode).ok_or_else(overflow)?)?;
    Ok(match ac {
        Some(currency) => Value::Money {
            currency: currency.to_owned(),
            minor: quotient,
        },
        None => Value::Integer(quotient),
    })
}

/// `div_*(numerator, denominator)`: the exact quotient rounded once by `mode`.
/// Money divided by Integer stays Money; every other quotient is an Integer.
pub(crate) fn divide_values(
    numerator: &Value,
    denominator: &Value,
    mode: Rounding,
) -> Result<Value, String> {
    let (nm, ns, nc) = rational(numerator).ok_or_else(not_numeric)?;
    let (dm, ds, dc) = rational(denominator).ok_or_else(not_numeric)?;
    if let (Some(left), Some(right)) = (nc, dc)
        && left != right
    {
        return Err(mixed(left, right));
    }
    if nc.is_none() && dc.is_some() {
        return Err("cannot divide a non-Money value by Money".to_owned());
    }
    if dm == 0 {
        return Err("division by zero".to_owned());
    }
    let n = nm
        .checked_mul(pow10(ds).ok_or_else(overflow)?)
        .ok_or_else(overflow)?;
    let d = dm
        .checked_mul(pow10(ns).ok_or_else(overflow)?)
        .ok_or_else(overflow)?;
    let quotient = narrow(divide(n, d, mode).ok_or_else(overflow)?)?;
    Ok(match (nc, dc) {
        (Some(currency), None) => Value::Money {
            currency: currency.to_owned(),
            minor: quotient,
        },
        _ => Value::Integer(quotient),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_modes_handle_ties_and_signs() {
        let cases = [
            // (n, d, floor, ceil, trunc, half_up, half_even)
            (5, 2, 2, 3, 2, 3, 2),
            (7, 2, 3, 4, 3, 4, 4),
            (-5, 2, -3, -2, -2, -3, -2),
            (-7, 2, -4, -3, -3, -4, -4),
            (5, -2, -3, -2, -2, -3, -2),
            (1, 3, 0, 1, 0, 0, 0),
            (2, 3, 0, 1, 0, 1, 1),
            (-2, 3, -1, 0, 0, -1, -1),
            (6, 3, 2, 2, 2, 2, 2),
        ];
        for (n, d, floor, ceil, trunc, half_up, half_even) in cases {
            assert_eq!(divide(n, d, Rounding::Floor), Some(floor), "{n}/{d} floor");
            assert_eq!(divide(n, d, Rounding::Ceil), Some(ceil), "{n}/{d} ceil");
            assert_eq!(divide(n, d, Rounding::Trunc), Some(trunc), "{n}/{d} trunc");
            assert_eq!(
                divide(n, d, Rounding::HalfUp),
                Some(half_up),
                "{n}/{d} half up"
            );
            assert_eq!(
                divide(n, d, Rounding::HalfEven),
                Some(half_even),
                "{n}/{d} half even"
            );
        }
        assert_eq!(divide(1, 0, Rounding::Floor), None);
        assert_eq!(divide(i128::MIN, -1, Rounding::Floor), None);
    }
}
