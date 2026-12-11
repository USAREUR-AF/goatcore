//! `set_language` reaches `render_entry` (its own process: the language is set once).

#[test]
fn a_set_language_renders_entries_bilingual() {
    goat_errors::set_language("fr");
    let e = goat_errors::explain("GB-002").unwrap();
    let out = goat_errors::render_entry(e, "");
    assert!(out.contains(&format!("(en: {})", e.what)), "{out}");
}
