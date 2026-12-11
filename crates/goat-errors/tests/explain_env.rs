//! `explain_on_stderr` reads GOAT_EXPLAIN (its own process: the test sets it).

#[test]
fn goat_explain_decides_whether_stderr_gets_the_interpretation() {
    std::env::set_var("GOAT_EXPLAIN", "1");
    assert!(goat_errors::explain_on_stderr());
    std::env::set_var("GOAT_EXPLAIN", "0");
    assert!(!goat_errors::explain_on_stderr());
}
