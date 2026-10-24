//! The run's two instants: the day it is for and the deadline after which it
//! launches nothing.

use crate::config::RunConfig;
use time::{Date, Duration, OffsetDateTime, PrimitiveDateTime, Time};

/// The soft deadline of the run for `date`: the configured number of hours
/// after the timer hour on that day, UTC.
///
/// # Panics
///
/// Never for a configuration that loaded, whose timer hour is under 24.
#[must_use]
pub fn deadline(date: Date, run: &RunConfig) -> OffsetDateTime {
    let timer = Time::from_hms(run.timer_hour_utc, 0, 0).expect("the timer hour is under 24");
    PrimitiveDateTime::new(date, timer).assume_utc()
        + Duration::hours(i64::from(run.deadline_hours))
}

/// Today's date in UTC.
#[must_use]
pub fn today_utc() -> Date {
    OffsetDateTime::now_utc().date()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn the_deadline_is_the_deadline_hours_after_the_timer_hour() {
        let run = RunConfig {
            timer_hour_utc: 1,
            deadline_hours: 5,
            worker_timeout_minutes: 45,
            execution_cap: 3,
            audit_one_in: 1,
            size_bound: 400,
            deferral_age_days: 90,
        };
        assert_eq!(
            deadline(time::macros::date!(2026 - 10 - 24), &run),
            datetime!(2026-10-24 06:00 UTC)
        );
    }
}
