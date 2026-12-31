//! Days of the calendar: the month the bar's dashboard shows, its weeks and their numbers.

/// A day, counted from 1970-01-01.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day(pub i64);

impl Day {
    /// Day `day` (1..31) of month `month` (1..12).
    pub fn new(year: i64, month: u32, day: u32) -> Day {
        // Years beginning in March: a leap day is their last one.
        let year = if month <= 2 { year - 1 } else { year };
        let month = (i64::from(month) + 9) % 12;
        let days = year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
        // (719 468 days from the first of these years, 0000-03-01, to 1970-01-01.)
        Day(days + (153 * month + 2) / 5 + i64::from(day) - 1 - 719_468)
    }

    /// Its year, its month (1..12) and its day there (1..31).
    pub fn date(self) -> (i64, u32, u32) {
        // (Never too late a year to begin with.)
        let mut year = 1970 + self.0.div_euclid(if self.0 < 0 { 365 } else { 366 });
        while Day::new(year + 1, 1, 1) <= self {
            year += 1;
        }
        let month = (2..=12).rev().find(|m| Day::new(year, *m, 1) <= self).unwrap_or(1);
        (year, month, (self.0 - Day::new(year, month, 1).0) as u32 + 1)
    }

    /// 0 on a Monday, 6 on a Sunday.
    pub fn weekday(self) -> u32 {
        // 1970-01-01 was a Thursday.
        (self.0 + 3).rem_euclid(7) as u32
    }

    /// Its place in its year, from 1.
    pub fn in_year(self) -> u32 {
        (self.0 - Day::new(self.date().0, 1, 1).0) as u32 + 1
    }
}

/// How a region counts its weeks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Weeks {
    /// The day they begin with: 0 for Monday, 6 for Sunday.
    pub first: u32,
    /// How many of its days the first week of a year has in January, at least: 1, 4 or 7.
    pub least: u32,
}

impl Weeks {
    /// The day the week of `day` begins with.
    pub fn start(self, day: Day) -> Day {
        Day(day.0 - i64::from((day.weekday() + 7 - self.first) % 7))
    }

    /// The number of the week of `day` in its year (the first days of January may be in the last
    /// week of the year before, the last ones of December in the first of the next).
    pub fn number(self, day: Day) -> u32 {
        let (start, year) = (self.start(day), day.date().0);
        let first = |year| self.start(Day::new(year, 1, self.least));
        let from = [year + 1, year].map(first).into_iter().find(|f| *f <= start);
        ((start.0 - from.unwrap_or_else(|| first(year - 1)).0) / 7) as u32 + 1
    }
}

/// The month `by` months after `month` (1..12) of `year`.
pub fn month_after((year, month): (i64, u32), by: i64) -> (i64, u32) {
    let months = year * 12 + i64::from(month) - 1 + by;
    (months.div_euclid(12), months.rem_euclid(12) as u32 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISO: Weeks = Weeks { first: 0, least: 4 };
    const US: Weeks = Weeks { first: 6, least: 1 };

    #[test]
    fn days_and_dates() {
        assert_eq!(Day::new(1970, 1, 1), Day(0));
        assert_eq!(Day::new(2026, 12, 31), Day(20_818));
        assert_eq!(Day::new(2026, 12, 31).weekday(), 3);
        assert_eq!(Day::new(2026, 12, 31).in_year(), 365);
        assert_eq!(Day::new(2028, 12, 31).in_year(), 366);
        // Every day for 130 years, 1900 (not a leap year) and 2000 (one) among them.
        let mut before = Day::new(1899, 12, 31);
        for n in before.0 + 1..Day::new(2030, 1, 1).0 {
            let day = Day(n);
            let (y, m, d) = day.date();
            assert_eq!(Day::new(y, m, d), day, "{y}-{m}-{d}");
            assert!(d == 1 || d == before.date().2 + 1, "{y}-{m}-{d}");
            assert_eq!(day.weekday(), (before.weekday() + 1) % 7);
            before = day;
        }
        assert_eq!(Day::new(1900, 3, 1).0 - Day::new(1900, 2, 28).0, 1);
        assert_eq!(Day::new(2000, 3, 1).0 - Day::new(2000, 2, 28).0, 2);
    }

    #[test]
    fn week_numbers_of_a_region() {
        let iso = |y, m, d| ISO.number(Day::new(y, m, d));
        // 2026 has 53 weeks, the last one goes on until January 3rd.
        assert_eq!([iso(2026, 1, 1), iso(2026, 12, 27), iso(2026, 12, 31)], [1, 52, 53]);
        assert_eq!([iso(2027, 1, 3), iso(2027, 1, 4)], [53, 1]);
        // The last days of a year in the first week of the next one.
        assert_eq!([iso(2024, 12, 29), iso(2024, 12, 30), iso(2025, 1, 1)], [52, 1, 1]);
        // Weeks from Sunday, the first one that of January 1st.
        let us = |y, m, d| US.number(Day::new(y, m, d));
        assert_eq!([us(2026, 1, 1), us(2026, 1, 3), us(2026, 1, 4)], [1, 1, 2]);
        assert_eq!(US.start(Day::new(2026, 12, 31)), Day::new(2026, 12, 27));
        // The first whole week: the days before are in the last one of the year before.
        let whole = Weeks { first: 0, least: 7 };
        assert_eq!(whole.number(Day::new(2026, 1, 5)), 1);
        assert_eq!(whole.number(Day::new(2026, 1, 4)), 52);
    }

    #[test]
    fn months_go_on_across_the_years() {
        assert_eq!(month_after((2026, 12), 1), (2027, 1));
        assert_eq!(month_after((2026, 12), -12), (2025, 12));
        assert_eq!(month_after((2026, 1), -1), (2025, 12));
        assert_eq!(month_after((2026, 5), 0), (2026, 5));
    }
}
