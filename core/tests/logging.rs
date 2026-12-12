//! App log file (R-038).

use camhub_core::applog::{app_log, install_panic_logging, log_error, log_path};

#[test]
fn r038_errors_and_panics_are_appended_with_timestamp() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("Logs/Kshan");
    std::env::set_var("CAMHUB_LOG_DIR", &logs);
    assert_eq!(log_path(), logs.join("kshan.log").to_string_lossy());

    log_error("backup", "Not enough space on Disk");
    app_log("error".into(), "swift".into(), "Upload failed\nsecond line".into());
    app_log("warning".into(), "live".into(), "bitrate dropped".into());

    install_panic_logging();
    install_panic_logging(); // twice is harmless
    let r = std::thread::Builder::new().name("boom".into()).spawn(|| panic!("test panic 42")).unwrap().join();
    assert!(r.is_err());

    let text = std::fs::read_to_string(log_path()).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4, "{text}");
    for l in &lines {
        let ts = l.split_whitespace().next().unwrap();
        assert!(chrono::DateTime::parse_from_rfc3339(ts).is_ok(), "bad timestamp in {l}");
    }
    assert!(lines[0].ends_with(" [backup] Not enough space on Disk"), "{}", lines[0]);
    assert!(lines[1].ends_with(" [swift] Upload failed | second line"), "{}", lines[1]);
    assert!(lines[2].ends_with(" [live] WARNING: bitrate dropped"), "{}", lines[2]);
    assert!(lines[3].contains(" [panic] thread 'boom' panicked at "), "{}", lines[3]);
    assert!(lines[3].ends_with(": test panic 42"), "{}", lines[3]);
}
