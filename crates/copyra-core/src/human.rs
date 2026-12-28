//! Numbers as Vietnamese readers expect them: `1.234,5`.

use std::time::Duration;

pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut value, mut unit) = (n as f64, 0);
    // 999.95 would round up to a four-digit figure.
    while value >= 999.95 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let digits = usize::from(unit > 0 && value < 99.95);
    format!("{value:.digits$} {}", UNITS[unit]).replace('.', ",")
}

pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

pub fn duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0 => "dưới 1 giây".into(),
        1..60 => format!("{s} giây"),
        60..3600 => format!("{} phút {} giây", s / 60, s % 60),
        _ => format!("{} giờ {} phút", s / 3600, s % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1536), "1,5 KB");
        assert_eq!(bytes(1023), "1,0 KB");
        assert_eq!(bytes(250 << 20), "250 MB");
        assert_eq!(count(7), "7");
        assert_eq!(count(1234567), "1.234.567");
        assert_eq!(duration(Duration::from_secs(75)), "1 phút 15 giây");
    }
}
