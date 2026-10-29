use lorebard_core::model::{EntryPatch, NewEntry};
use lorebard_core::Workspace;

#[test]
fn update_and_delete_entry_keep_id_date_and_file() {
    let dir = std::env::temp_dir().join(format!("lore-test-entries-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let ws = Workspace::init(&dir, "t", "").unwrap();
    let e = ws
        .add_entry(NewEntry {
            title: "First".into(),
            kind: "fix".into(),
            request: "do it".into(),
            ..Default::default()
        })
        .unwrap();

    let patch = EntryPatch {
        title: Some("Renamed".into()),
        kind: Some("feature".into()),
        modules: Some(vec!["back/auth".into()]),
        body: Some("## Notes\n\nnew".into()),
        ..Default::default()
    };
    let u = ws.update_entry(&e.meta.id, patch).unwrap();
    assert_eq!((u.meta.id.as_str(), u.meta.date, u.file.as_str()), (e.meta.id.as_str(), e.meta.date, e.file.as_str()));
    let reread = ws.entry(&e.meta.id).unwrap().unwrap();
    assert_eq!(reread.meta.title, "Renamed");
    assert_eq!(reread.meta.kind, "feature");
    assert!(reread.body.starts_with("# Renamed\n\n## Notes\n\nnew"));

    // title-only edit rewrites the heading but keeps the rest of the body
    ws.update_entry(&e.meta.id, EntryPatch { title: Some("Again".into()), ..Default::default() }).unwrap();
    let body = ws.entry(&e.meta.id).unwrap().unwrap().body;
    assert!(body.starts_with("# Again\n\n## Notes"), "{body}");

    assert!(ws.update_entry(&e.meta.id, EntryPatch { kind: Some("bogus".into()), ..Default::default() }).is_err());
    ws.delete_entry(&e.meta.id).unwrap();
    assert!(ws.entry(&e.meta.id).unwrap().is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}
