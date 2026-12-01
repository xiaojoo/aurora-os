use chrono::Datelike;

pub const INITIAL_TERMINAL: &str = "Aurora OS 0.9 · 内核 aurora-kernel 0.9.3 · x86_64\n\naurora@desktop:~$ uname -a\nAurora 0.9.3 #1 SMP x86_64 capability-kernel\naurora@desktop:~$ lsdev\npci 00:1f.2 AHCI       ok\npci 00:04.0 NVMe       ok\npci 00:03.0 virtio-net warn\nAuroraFS 使用率 80%";

pub fn clock_parts<Tz: chrono::TimeZone>(now: &chrono::DateTime<Tz>) -> (String, String, String)
where
    Tz::Offset: std::fmt::Display,
{
    let weekday = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"]
        [now.weekday().num_days_from_monday() as usize];
    (
        now.format("%H:%M").to_string(),
        now.format("%Y/%m/%d").to_string(),
        format!(
            "{}年{}月{}日 {}",
            now.year(),
            now.month(),
            now.day(),
            weekday
        ),
    )
}

/// 终端行类型,与 `TerminalLine.kind` 对应。
pub const KIND_PLAIN: i32 = 0;
pub const KIND_PROMPT: i32 = 1;
pub const KIND_WARN: i32 = 2;
pub const KIND_DIM: i32 = 3;

/// 按内容给终端行分类:命令行、告警、普通输出。
pub fn classify_line(line: &str) -> i32 {
    if line.starts_with("aurora@desktop:~$") {
        KIND_PROMPT
    } else if line.contains(" warn") || line.contains("警告") || line.contains("command not found")
    {
        KIND_WARN
    } else if line.starts_with("Aurora OS ") {
        KIND_DIM
    } else {
        KIND_PLAIN
    }
}

pub fn search_matches(text: &str, query: &str) -> bool {
    let query = query.trim();
    query.is_empty() || text.to_lowercase().contains(&query.to_lowercase())
}

/// Return the deterministic response for the built-in desktop terminal.
pub fn terminal_response(command: &str) -> String {
    match command.trim() {
        "uname" | "uname -a" => "Aurora 0.9.3 #1 SMP x86_64 capability-kernel".to_string(),
        "lsdev" => [
            "pci 00:1f.2 AHCI       ok",
            "pci 00:04.0 NVMe       ok",
            "pci 00:03.0 virtio-net warn",
            "AuroraFS 使用率 80%",
        ]
        .join("\n"),
        "help" | "?" => ["uname", "lsdev", "help", "clear"].join("  "),
        "clear" => String::new(),
        "" => String::new(),
        other => format!("aurora: command not found: {other}"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn classify_marks_prompt_and_warn() {
        assert_eq!(
            super::classify_line("aurora@desktop:~$ uname"),
            super::KIND_PROMPT
        );
        assert_eq!(
            super::classify_line("pci 00:03.0 virtio-net warn"),
            super::KIND_WARN
        );
        assert_eq!(
            super::classify_line("pci 00:1f.2 AHCI       ok"),
            super::KIND_PLAIN
        );
    }

    use super::{terminal_response, INITIAL_TERMINAL};

    #[test]
    fn clock_parts_formats_design_strings() {
        let parsed = chrono::DateTime::parse_from_rfc3339("2026-11-28T20:21:00+08:00");
        assert!(parsed.is_ok());
        if let Ok(now) = parsed {
            assert_eq!(
                super::clock_parts(&now),
                (
                    "20:21".to_string(),
                    "2026/11/28".to_string(),
                    "2026年11月28日 周六".to_string()
                )
            );
        }
    }

    #[test]
    fn initial_terminal_has_boot_and_device_output() {
        assert!(INITIAL_TERMINAL.contains("Aurora OS 0.9"));
        assert!(INITIAL_TERMINAL.contains("virtio-net"));
    }

    #[test]
    fn uname_reports_kernel() {
        assert!(terminal_response("uname -a").contains("capability-kernel"));
    }

    #[test]
    fn lsdev_reports_devices_and_warning() {
        let output = terminal_response("lsdev");
        assert!(output.contains("AHCI"));
        assert!(output.contains("virtio-net"));
        assert!(output.contains("warn"));
    }

    #[test]
    fn help_lists_commands() {
        assert_eq!(terminal_response("help"), "uname  lsdev  help  clear");
    }

    #[test]
    fn clear_returns_empty_output() {
        assert!(terminal_response("clear").is_empty());
    }

    #[test]
    fn search_matches_substring_case_insensitively() {
        assert!(super::search_matches("显示与外观", "外观"));
        assert!(super::search_matches("Aurora Desktop", "DESKTOP"));
        assert!(super::search_matches("任何内容", ""));
        assert!(!super::search_matches("声音", "网络"));
    }

    #[test]
    fn unknown_command_is_explicit() {
        assert!(terminal_response("missing").contains("command not found"));
    }
}
