//! Display formatting helpers for Task Manager values.

pub fn format_cpu(cpu: f32) -> String {
    if cpu <= 0.0 {
        "0%".to_string()
    } else if cpu < 10.0 {
        format!("{:.1}%", cpu)
    } else {
        format!("{:.0}%", cpu.clamp(0.0, 100.0))
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * KB;
    const GB: f64 = 1024.0 * MB;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn format_rate(bytes_per_sec: u64) -> String {
    if bytes_per_sec == 0 {
        win_locale::tr("0 MB/秒").to_string()
    } else {
        win_locale::tr_format!("{:.1} MB/秒", bytes_per_sec as f64 / (1024.0 * 1024.0))
    }
}

/// Formats combined network throughput in decimal Mbps, matching Task Manager.
pub fn format_network_rate(bytes_per_sec: u64) -> String {
    let mbps = bytes_per_sec as f64 * 8.0 / 1_000_000.0;
    if mbps < 0.05 {
        "0 Mbps".to_string()
    } else if mbps < 10.0 {
        format!("{mbps:.1} Mbps")
    } else {
        format!("{mbps:.0} Mbps")
    }
}

/// Formats large counts with thousands separators (e.g. `3,214`).
pub fn format_count(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{format_bytes, format_count, format_cpu, format_network_rate, format_rate};

    #[test]
    fn formats_cpu_memory_rate_and_counts() {
        assert_eq!(format_cpu(0.0), "0%");
        assert_eq!(format_cpu(-1.0), "0%");
        assert_eq!(format_cpu(0.44), "0.4%");
        assert_eq!(format_cpu(12.6), "13%");
        assert_eq!(format_cpu(150.0), "100%");

        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(5 * 1024), "5 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024 / 2), "2.5 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.0 GB");

        assert_eq!(format_rate(0), "0 MB/秒");
        assert_eq!(format_rate(1024 * 1024), "1.0 MB/秒");

        assert_eq!(format_network_rate(0), "0 Mbps");
        assert_eq!(format_network_rate(1_250_000), "10 Mbps");
        assert_eq!(format_network_rate(125_000), "1.0 Mbps");
        assert_eq!(format_network_rate(100), "0 Mbps");

        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1,000");
        assert_eq!(format_count(12_345_678), "12,345,678");
    }
}
