//! `write_report` writes the text and its interpretation under $HOME (its own
//! process: the test sets HOME).

#[test]
fn a_report_is_written_under_home_with_the_text_and_its_interpretation() {
    let home = std::env::temp_dir().join(format!("goat-errors-report-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    let text = "GB-002: unknown goatnet\n";
    let i = goat_errors::interpret(text);
    let path = goat_errors::write_report(text, &i, "goat").unwrap();
    let body = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_dir_all(&home).unwrap();
    assert_eq!(path.parent().unwrap(), home.join(goat_errors::REPORT_DIR));
    assert!(
        path.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("goat-"),
        "{path:?}"
    );
    assert!(body.starts_with("# goat error report\n"), "{body}");
    assert!(
        body.contains(
            "## text\n\nGB-002: unknown goatnet\n\n## interpretation\n\n  [code]\n  GB-002 — "
        ),
        "{body}"
    );
}
