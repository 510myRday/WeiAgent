use std::str::FromStr;

use chrono::{DateTime, FixedOffset, Utc};
use cron::Schedule;

use crate::error::{AppError, AppResult};

// The cron crate uses 1=Sunday and intersects the two day fields. Our public
// five-field syntax follows crontab: 0/7=Sunday and restricted day fields are ORed.
pub(crate) fn parse(expression: &str) -> AppResult<Vec<Schedule>> {
    let fields = expression.split_whitespace().collect::<Vec<_>>();
    if fields.len() != 5 {
        return Err(AppError::BadRequest(
            "schedule must use exactly five cron fields: minute hour day-of-month month day-of-week".to_string(),
        ));
    }
    let weekday = weekdays(fields[4])?;
    let parse_one = |day: &str, weekday: &str| {
        Schedule::from_str(&format!(
            "0 {} {} {day} {} {weekday}",
            fields[0], fields[1], fields[3]
        ))
        .map_err(|error| {
            AppError::BadRequest(format!("invalid cron schedule '{expression}': {error}"))
        })
    };
    // Validate both fields together even when they will be split for OR matching.
    let combined = parse_one(fields[2], &weekday)?;
    if !fields[2].contains('*') && !fields[4].contains('*') {
        Ok(vec![parse_one(fields[2], "*")?, parse_one("*", &weekday)?])
    } else {
        Ok(vec![combined])
    }
}

fn weekdays(field: &str) -> AppResult<String> {
    let invalid = || AppError::BadRequest(format!("invalid cron day-of-week '{field}'"));
    let day = |value: &str| -> AppResult<usize> {
        let number = match value.to_ascii_lowercase().as_str() {
            "sun" | "sunday" => 0,
            "mon" | "monday" => 1,
            "tue" | "tues" | "tuesday" => 2,
            "wed" | "wednesday" => 3,
            "thu" | "thurs" | "thursday" => 4,
            "fri" | "friday" => 5,
            "sat" | "saturday" => 6,
            _ => value.parse::<usize>().map_err(|_| invalid())?,
        };
        if number > 7 {
            return Err(invalid());
        }
        Ok(number)
    };
    let mut selected = [false; 7];
    for item in field.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => (range, step.parse::<usize>().map_err(|_| invalid())?),
            None => (item, 1),
        };
        if step == 0 {
            return Err(invalid());
        }
        let (start, end) = if range == "*" {
            (0, 7)
        } else if let Some((start, end)) = range.split_once('-') {
            (day(start)?, day(end)?)
        } else {
            let start = day(range)?;
            (start, if item.contains('/') { 7 } else { start })
        };
        if start > end {
            return Err(invalid());
        }
        for value in (start..=end).step_by(step) {
            selected[value % 7] = true;
        }
    }
    Ok(selected
        .iter()
        .enumerate()
        .filter(|(_, enabled)| **enabled)
        .map(|(day, _)| (day + 1).to_string())
        .collect::<Vec<_>>()
        .join(","))
}

pub(crate) fn next_run_at(
    expression: &str,
    timezone_offset: &str,
    after: DateTime<Utc>,
) -> AppResult<DateTime<Utc>> {
    let schedules = parse(expression)?;
    let offset = parse_timezone_offset(timezone_offset)?;
    let local_after = after.with_timezone(&offset);
    schedules
        .iter()
        .filter_map(|schedule| schedule.after(&local_after).next())
        .min()
        .map(|value| value.with_timezone(&Utc))
        .ok_or_else(|| AppError::BadRequest("cron schedule has no future occurrence".to_string()))
}

pub(crate) fn parse_timezone_offset(value: &str) -> AppResult<FixedOffset> {
    if !value.is_ascii()
        || value.len() != 6
        || !matches!(value.as_bytes().first(), Some(b'+') | Some(b'-'))
        || value.as_bytes()[3] != b':'
        || ![1, 2, 4, 5]
            .iter()
            .all(|index| value.as_bytes()[*index].is_ascii_digit())
    {
        return Err(AppError::BadRequest(
            "timezone_offset must use ±HH:MM format".to_string(),
        ));
    }
    let hours = value[1..3]
        .parse::<i32>()
        .map_err(|_| AppError::BadRequest("invalid timezone hour".to_string()))?;
    let minutes = value[4..6]
        .parse::<i32>()
        .map_err(|_| AppError::BadRequest("invalid timezone minute".to_string()))?;
    if hours > 23 || minutes > 59 {
        return Err(AppError::BadRequest(
            "timezone_offset is out of range".to_string(),
        ));
    }
    let seconds = (hours * 3600 + minutes * 60) * if &value[0..1] == "-" { -1 } else { 1 };
    FixedOffset::east_opt(seconds)
        .ok_or_else(|| AppError::BadRequest("timezone_offset is invalid".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_standard_weekdays_ranges_lists_and_steps() {
        for (field, expected) in [
            ("0", "1"),
            ("7", "1"),
            ("1-5", "2,3,4,5,6"),
            ("5-7", "1,6,7"),
            ("MON-FRI", "2,3,4,5,6"),
            ("0,mon,7", "1,2"),
            ("*/2", "1,3,5,7"),
            ("1-5/2", "2,4,6"),
        ] {
            assert_eq!(weekdays(field).unwrap(), expected, "{field}");
        }
        for field in ["8", "-1", "5-1", "*/0", "1,,2", "*/", "monkey", "1/2/3"] {
            assert!(weekdays(field).is_err(), "{field}");
        }
    }
}
