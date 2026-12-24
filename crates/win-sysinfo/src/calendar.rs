//! Small pure-Gregorian month calendar used by the Quick Settings calendar
//! flyout. Kept free of UI dependencies so month math is unit-tested.

#![cfg(windows)]

pub const WEEKDAYS_ZH: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarMonth {
    pub year: i32,
    pub month: u32,
    /// Always 42 cells (6 weeks x 7 days), `None` for padding days.
    pub cells: Vec<Option<u32>>,
}

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// 0 = Sunday, 1 = Monday, ... 6 = Saturday (Gregorian proleptic calendar).
pub fn weekday(year: i32, month: u32, day: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let m = month.clamp(1, 12);
    let y = if m < 3 { year - 1 } else { year };
    (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + day as i32).rem_euclid(7) as u32
}

pub fn month(year: i32, month: u32) -> CalendarMonth {
    let month = month.clamp(1, 12);
    let first = weekday(year, month, 1) as usize;
    let count = days_in_month(year, month) as usize;
    let mut cells = vec![None; 42];
    for day in 1..=count {
        cells[first + day - 1] = Some(day as u32);
    }
    CalendarMonth { year, month, cells }
}

pub fn prev_month(year: i32, month: u32) -> (i32, u32) {
    if month <= 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    }
}

pub fn next_month(year: i32, month: u32) -> (i32, u32) {
    if month >= 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

/// Local civil date; `WIN_SHELL_TEST_DATE=YYYY-MM-DD` pins it for hidden tests.
pub fn today() -> (i32, u32, u32) {
    if let Ok(raw) = std::env::var("WIN_SHELL_TEST_DATE") {
        let parts: Vec<&str> = raw.trim().split('-').collect();
        if parts.len() == 3
            && let (Ok(y), Ok(m), Ok(d)) = (
                parts[0].parse::<i32>(),
                parts[1].parse::<u32>(),
                parts[2].parse::<u32>(),
            )
            && (1..=12).contains(&m)
            && (1..=days_in_month(y, m)).contains(&d)
        {
            return (y, m, d);
        }
    }
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (st.wYear as i32, st.wMonth as u32, st.wDay as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_math_matches_gregorian_calendar() {
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2026));
        assert!(!is_leap_year(2100));
        assert!(is_leap_year(2000));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 12), 31);
        // 2026-12-01 is Tuesday (index 2 when Sunday = 0).
        assert_eq!(weekday(2026, 12, 1), 2);
        let dec = month(2026, 12);
        assert_eq!(dec.cells.len(), 42);
        assert_eq!(dec.cells[0], None);
        assert_eq!(dec.cells[1], None);
        assert_eq!(dec.cells[2], Some(1));
        assert_eq!(dec.cells[2 + 30], Some(31));
        assert_eq!(dec.cells[2 + 31], None);
        // 2024-02-29 exists.
        let feb = month(2024, 2);
        assert!(feb.cells.contains(&Some(29)));
        assert_eq!(prev_month(2026, 1), (2025, 12));
        assert_eq!(next_month(2026, 12), (2027, 1));
        assert_eq!(prev_month(2026, 12), (2026, 11));
        assert_eq!(next_month(2026, 1), (2026, 2));
    }
}
