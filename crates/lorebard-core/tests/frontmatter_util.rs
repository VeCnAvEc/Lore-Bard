use lorebard_core::frontmatter::{parse, render, split};
use lorebard_core::model::ModuleMeta;
use lorebard_core::util::{first_heading, normalize_module_id, rel_slash, slugify};
use std::path::Path;

#[test]
fn split_basic_crlf_and_bom() {
    assert_eq!(split("---\na: 1\n---\nbody\n"), Some(("a: 1\n", "body\n")));
    assert_eq!(split("---\r\na: 1\r\n---\r\nbody\r\n"), Some(("a: 1\r\n", "body\r\n")));
    assert_eq!(split("\u{feff}---\na: 1\n---\nbody"), Some(("a: 1\n", "body")));
    // closing fence at EOF without newline
    assert_eq!(split("---\na: 1\n---"), Some(("a: 1\n", "")));
}

#[test]
fn split_without_or_unterminated_frontmatter() {
    assert_eq!(split("# Title\n\nbody"), None);
    assert_eq!(split("---\na: 1\nno closing fence"), None);
    assert_eq!(split(""), None);
    // `---` must be the very first line
    assert_eq!(split("\n---\na: 1\n---\n"), None);
}

#[test]
fn split_empty_frontmatter_and_hr_in_body() {
    assert_eq!(split("---\n---\nbody"), Some(("", "body")));
    let (fm, body) = split("---\nid: x\n---\ntext\n\n---\n\nmore\n").unwrap();
    assert_eq!(fm, "id: x\n");
    assert_eq!(body, "text\n\n---\n\nmore\n");
}

#[test]
fn parse_defaults_and_errors() {
    let (meta, body): (ModuleMeta, String) = parse("# Only body\n").unwrap();
    assert!(meta.id.is_empty());
    assert_eq!(body, "# Only body\n");
    // a BOM must not hide the first heading
    let (_, body): (ModuleMeta, String) = parse("\u{feff}# Title\n").unwrap();
    assert_eq!(first_heading(&body).as_deref(), Some("Title"));

    let (meta, body): (ModuleMeta, String) = parse("---\n---\n\n\nbody").unwrap();
    assert!(meta.id.is_empty());
    assert_eq!(body, "body");

    let (meta, body): (ModuleMeta, String) =
        parse("---\r\nid: back/auth\r\ndepends_on: [back/db]\r\n---\r\n\r\n# Auth\r\n").unwrap();
    assert_eq!(meta.id, "back/auth");
    assert_eq!(meta.depends_on, vec!["back/db"]);
    assert_eq!(body, "# Auth\r\n");

    assert!(parse::<ModuleMeta>("---\nid: [unclosed\n---\nbody").is_err());
}

#[test]
fn render_parse_roundtrip() {
    let meta = ModuleMeta {
        id: "back/auth".into(),
        title: "Auth: JWT — сессии".into(),
        repo: Some("back".into()),
        summary: "line with: colon and \"quotes\"".into(),
        paths: vec!["src/auth".into()],
        depends_on: vec!["back/db".into()],
        tags: vec!["security".into()],
        ..Default::default()
    };
    let body = "# Auth\n\ntext\n\n---\n\nafter rule\n";
    let text = render(&meta, &format!("\n\n{body}")).unwrap();
    assert!(text.starts_with("---\n"));
    let (back, parsed_body): (ModuleMeta, String) = parse(&text).unwrap();
    assert_eq!(back.id, meta.id);
    assert_eq!(back.title, meta.title);
    assert_eq!(back.repo, meta.repo);
    assert_eq!(back.summary, meta.summary);
    assert_eq!(back.paths, meta.paths);
    assert_eq!(back.depends_on, meta.depends_on);
    assert_eq!(back.tags, meta.tags);
    assert_eq!(parsed_body, body);
    // empty optional fields are not serialized
    let bare = render(&ModuleMeta { id: "a".into(), ..Default::default() }, "b").unwrap();
    assert!(!bare.contains("summary") && !bare.contains("repo") && !bare.contains("depends_on"));
}

#[test]
fn slugify_cases() {
    assert_eq!(slugify("Fix login redirect loop"), "fix-login-redirect-loop");
    assert_eq!(slugify("  Hello, World!!  "), "hello-world");
    assert_eq!(slugify("Починить вход"), "починить-вход");
    assert_eq!(slugify("C++ / Rust: FFI"), "c-rust-ffi");
    assert_eq!(slugify("!!!"), "");
    let long = slugify(&"word ".repeat(40));
    assert!(long.chars().count() <= 60);
    assert!(!long.ends_with('-'));
    assert_eq!(slugify(&"я".repeat(100)).chars().count(), 60);
}

#[test]
fn normalize_module_id_cases() {
    assert_eq!(normalize_module_id("back/auth").unwrap(), "back/auth");
    assert_eq!(normalize_module_id(" /Back/Auth/ ").unwrap(), "back/auth");
    assert_eq!(normalize_module_id("front\\pages\\settings").unwrap(), "front/pages/settings");
    assert_eq!(normalize_module_id("a-b_c.d/x1").unwrap(), "a-b_c.d/x1");
    for bad in ["", "  ", "/", "back//auth", "back/../etc", "./x", "back/a b", "back/вход", "a:b"] {
        assert!(normalize_module_id(bad).is_err(), "`{bad}` should be rejected");
    }
}

#[test]
fn small_helpers() {
    assert_eq!(first_heading("intro\n# Title \n## sub"), Some("Title".into()));
    assert_eq!(first_heading("## sub only"), None);
    let base = Path::new("root");
    assert_eq!(rel_slash(&base.join("a").join("b.md"), base), "a/b.md");
}
