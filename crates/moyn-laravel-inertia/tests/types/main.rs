//! The TypeScript a sample page struct is written as, and the check of the committed types.
//!
//! `TS_RS_EXPORT_DIR` is not set here, so ts-rs's folder is `./bindings`, under `tests/types/`.

use std::path::Path;

use moyn_laravel_inertia::{Kind, Later, Lazy, registered};
use serde::Serialize;
use ts_rs::TS;

#[derive(Serialize, TS)]
struct Week {
    /// The week's first day.
    starts: String,
    lessons: Lazy<Vec<Lesson>>,
    owed: Later<u32>,
}

#[derive(Serialize, TS)]
struct Lesson {
    subject: String,
}

moyn_laravel_inertia::page!(Week, "Timetable/Week");

#[derive(Serialize, TS)]
struct Common {
    locale: String,
}

moyn_laravel_inertia::shared!(Common);

#[derive(Serialize, TS)]
#[ts(optional_fields)]
struct WeekFlash {
    saved: Option<String>,
}

moyn_laravel_inertia::page_type!(WeekFlash);

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/types");

#[test]
fn a_lazy_field_is_typed_as_its_value_and_a_later_one_may_be_missing() {
    let cfg = ts_rs::Config::new();
    assert_eq!(
        Week::decl(&cfg),
        "type Week = { \n/**\n * The week's first day.\n */\nstarts: string, lessons: Array<Lesson>, owed: number | undefined, };"
    );
}

#[test]
fn every_registered_struct_is_listed_with_its_kind() {
    let mut listed: Vec<(&str, Kind)> = registered().map(|r| (r.props(), r.kind())).collect();
    listed.sort_by_key(|(props, _)| *props);
    assert_eq!(
        listed,
        [
            ("Common", Kind::Shared),
            ("Week", Kind::Page("Timetable/Week")),
            ("WeekFlash", Kind::Type),
        ]
    );
}

#[test]
fn the_committed_types_are_what_the_structs_make() {
    moyn_laravel_inertia::check::types(ROOT);
}

#[test]
fn a_type_that_drifted_fails_the_check() {
    let drifted = std::env::temp_dir().join(format!("moyn-laravel-inertia-drift-{}", std::process::id()));
    let bindings = drifted.join("bindings");
    std::fs::create_dir_all(&bindings).unwrap();
    for entry in std::fs::read_dir(Path::new(ROOT).join("bindings")).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), bindings.join(entry.file_name())).unwrap();
    }
    std::fs::write(bindings.join("Lesson.ts"), "export type Lesson = { topic: string };\n").unwrap();
    let failed = std::panic::catch_unwind(|| moyn_laravel_inertia::check::types(&drifted));
    let _ = std::fs::remove_dir_all(&drifted);
    let why = failed.expect_err("a changed file fails");
    let why = why.downcast_ref::<String>().map_or("", String::as_str);
    assert!(why.contains("Lesson.ts") && why.contains("pages:ts"), "{why}");
}
