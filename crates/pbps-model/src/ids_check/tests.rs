use super::*;
use crate::ids::IdsFile;
use crate::ids_tree::tests::{sample, tree};
use crate::ids_tree::{Placement, split};

const LAYOUT: Layout<'static> = Layout {
    schema_dir: "schema",
    ids_dir: ".pbps/ids",
};

fn decl(yaml: &str, kind: UidKind, name: &str) -> Declaration {
    Declaration {
        yaml: yaml.into(),
        kind,
        name: name.into(),
        renamed_from: None,
    }
}

/// The declarations that go with the live files of `tree()`; the dropped
/// ones have none.
fn decls() -> Vec<Declaration> {
    vec![
        decl("schema/dbo/customer.yml", UidKind::Table, "dbo.customer"),
        decl("schema/app/events.yml", UidKind::Table, "app.events"),
        decl("schema/dbo/orders.yaml", UidKind::Table, "dbo.orders"),
        decl("schema/roles/app_reader.yml", UidKind::Role, "app_reader"),
        decl("schema/types/status.yml", UidKind::Type, "dbo.status"),
        decl(
            "schema/extensions/pgcrypto.yml",
            UidKind::Extension,
            "pgcrypto",
        ),
    ]
}

fn run(ids: &BTreeMap<String, String>, declared: &[Declaration]) -> Vec<Finding> {
    check(&Input {
        layout: LAYOUT,
        declared,
        ids,
    })
}

fn codes(findings: &[Finding]) -> Vec<Code> {
    findings.iter().map(|f| f.code).collect()
}

fn only(findings: Vec<Finding>, code: Code) -> Finding {
    assert_eq!(codes(&findings), vec![code], "{findings:#?}");
    findings.into_iter().next().unwrap()
}

/// Replaces `from` once and proves it did.
fn edit(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from:?} must occur once");
    text.replacen(from, to, 1)
}

fn with(path: &str, text: String) -> BTreeMap<String, String> {
    let mut t = tree();
    t.insert(path.into(), text);
    t
}

fn set_line(text: &str, containing: &str, line: &str) -> String {
    let mut hit = 0;
    let out: Vec<&str> = text
        .lines()
        .map(|l| {
            if l.contains(containing) {
                hit += 1;
                line
            } else {
                l
            }
        })
        .collect();
    assert_eq!(hit, 1, "{containing:?} must match one line");
    out.join("\n") + "\n"
}

#[test]
fn a_consistent_tree_with_its_declarations_has_no_findings() {
    assert_eq!(run(&tree(), &decls()), vec![]);
}

#[test]
fn every_code_has_a_distinct_stable_text() {
    let all = [
        Code::YamlWithoutIds,
        Code::Orphan,
        Code::NameMismatch,
        Code::DuplicateUid,
        Code::DroppedButDeclared,
        Code::LiveColumnInDropped,
        Code::DuplicateName,
        Code::PathCollision,
        Code::CaseCollision,
        Code::NormalizationCollision,
        Code::ConflictMarkers,
        Code::Malformed,
        Code::SentinelMissing,
        Code::Format,
        Code::NotCanonical,
        Code::NameTooLong,
        Code::InvalidMapping,
    ];
    let texts: BTreeSet<&str> = all.iter().map(|c| c.as_str()).collect();
    assert_eq!(texts.len(), all.len());
    assert!(texts.iter().all(|t| t.starts_with("ids.")));
}

#[test]
fn a_declaration_without_an_identity_file_is_reported() {
    let mut ids = tree();
    ids.remove("dbo/customer.json");
    let f = only(run(&ids, &decls()), Code::YamlWithoutIds);
    assert_eq!(f.path, "schema/dbo/customer.yml");
    assert_eq!(
        f.message,
        "dbo.customer (schema/dbo/customer.yml) has no identity file at .pbps/ids/dbo/customer.json"
    );
    assert_eq!(f.remedy, "pbps plan");
}

#[test]
fn a_moved_declaration_is_one_orphan_not_also_a_missing_file() {
    let mut d = decls();
    d[0].yaml = "schema/sales/customer.yml".into();
    let f = only(run(&tree(), &d), Code::Orphan);
    assert_eq!(f.path, ".pbps/ids/dbo/customer.json");
    assert!(f.message.contains("dbo.customer"), "{}", f.message);
}

#[test]
fn two_files_that_could_take_the_moved_declaration_leave_it_reported_missing() {
    let mut ids = tree();
    let twin = ids["dbo/customer.json"]
        .replace("t_aaaaaa", "t_aaaaab")
        .replace("c_aaaaa1", "c_aaaaa5")
        .replace("c_aaaaa2", "c_aaaaa6")
        .replace("c_aaaaa3", "c_aaaaa7")
        .replace("c_aaaaa4", "c_aaaaa8");
    ids.insert("dbo/customer_copy.json".into(), twin);
    let mut d = decls();
    d[0].yaml = "schema/sales/customer.yml".into();
    let found = run(&ids, &d);
    assert!(codes(&found).contains(&Code::YamlWithoutIds), "{found:#?}");
}

#[test]
fn a_live_file_without_a_declaration_is_an_orphan() {
    let mut d = decls();
    d.remove(0);
    let f = only(run(&tree(), &d), Code::Orphan);
    assert_eq!(f.path, ".pbps/ids/dbo/customer.json");
    assert!(f.message.contains("names dbo.customer"), "{}", f.message);
}

#[test]
fn a_dropped_file_without_a_declaration_is_not_an_orphan() {
    // legacy.json, orders_old.json and old_role.json are dropped and
    // undeclared in the clean tree.
    assert!(!codes(&run(&tree(), &decls())).contains(&Code::Orphan));
}

#[test]
fn a_declaration_that_says_another_name_is_a_mismatch() {
    let mut d = decls();
    d[0].name = "dbo.client".into();
    let f = only(run(&tree(), &d), Code::NameMismatch);
    assert_eq!(f.path, ".pbps/ids/dbo/customer.json");
    assert!(f.message.contains("dbo.customer") && f.message.contains("dbo.client"));
}

#[test]
fn renamed_from_covers_a_name_that_has_not_been_synced_yet() {
    let mut d = decls();
    d[0].name = "dbo.client".into();
    d[0].renamed_from = Some("dbo.customer".into());
    assert_eq!(run(&tree(), &d), vec![]);
}

#[test]
fn a_declaration_of_another_kind_than_its_file_is_a_mismatch() {
    let mut d = decls();
    d[3].kind = UidKind::Extension;
    assert_eq!(codes(&run(&tree(), &d)), vec![Code::NameMismatch]);
}

#[test]
fn one_uid_in_two_files_is_reported_with_both_paths() {
    let mut ids = tree();
    ids.insert("dbo/copy.json".into(), ids["dbo/customer.json"].clone());
    let mut d = decls();
    d.push(decl("schema/dbo/copy.yml", UidKind::Table, "dbo.customer"));
    let found = run(&ids, &d);
    let f = found.iter().find(|f| f.code == Code::DuplicateUid).unwrap();
    assert!(
        f.message.contains(".pbps/ids/dbo/copy.json")
            && f.message.contains(".pbps/ids/dbo/customer.json"),
        "{}",
        f.message
    );
}

#[test]
fn one_uid_listed_twice_in_a_file_is_a_duplicate_uid() {
    let t = tree();
    let text = edit(&t["dbo/customer.json"], "\"c_aaaaa2\"", "\"c_aaaaa1\"");
    let f = only(
        run(&with("dbo/customer.json", text), &decls()),
        Code::DuplicateUid,
    );
    assert_eq!(f.path, ".pbps/ids/dbo/customer.json");
}

#[test]
fn a_dropped_file_whose_declaration_exists_is_reported() {
    let mut d = decls();
    d.push(decl("schema/dbo/legacy.yml", UidKind::Table, "dbo.legacy"));
    let f = only(run(&tree(), &d), Code::DroppedButDeclared);
    assert_eq!(f.path, ".pbps/ids/dbo/legacy.json");
    assert!(
        f.message.ends_with("schema/dbo/legacy.yml exists"),
        "{}",
        f.message
    );
}

#[test]
fn a_live_column_in_a_dropped_file_is_reported() {
    let t = tree();
    let text = set_line(
        &t["dbo/legacy.json"],
        "\"c_ccccc1\"",
        "    \"c_ccccc1\": \"id\",",
    );
    let f = only(
        run(&with("dbo/legacy.json", text), &decls()),
        Code::LiveColumnInDropped,
    );
    assert_eq!(f.path, ".pbps/ids/dbo/legacy.json");
}

#[test]
fn two_uids_with_one_name_are_reported_with_both_files() {
    let t = tree();
    let text = edit(
        &t["app/events.json"],
        "\"table\": \"app.events\"",
        "\"table\": \"dbo.customer\"",
    );
    let found = run(&with("app/events.json", text), &decls());
    let f = found
        .iter()
        .find(|f| f.code == Code::DuplicateName)
        .unwrap();
    assert!(
        f.message.contains("dbo/customer.json") && f.message.contains("app/events.json"),
        "{}",
        f.message
    );
}

#[test]
fn two_declarations_on_one_ids_path_collide() {
    let mut d = decls();
    d.push(decl(
        "schema/dbo/customer.yaml",
        UidKind::Table,
        "dbo.customer",
    ));
    let found = run(&tree(), &d);
    let f = found
        .iter()
        .find(|f| f.code == Code::PathCollision)
        .unwrap();
    assert_eq!(
        f.message,
        "schema/dbo/customer.yml and schema/dbo/customer.yaml both map to .pbps/ids/dbo/customer.json"
    );
}

#[test]
fn a_file_and_a_directory_of_one_name_collide_but_a_shared_prefix_does_not() {
    let mut d = decls();
    d.push(decl("schema/a.yml", UidKind::Table, "dbo.a"));
    d.push(decl("schema/a.json/b.yml", UidKind::Table, "dbo.b"));
    let found = run(&tree(), &d);
    let f = found
        .iter()
        .find(|f| f.code == Code::PathCollision)
        .expect("a file cannot also be a directory");
    assert!(
        f.message.contains("schema/a.yml") && f.message.contains("schema/a.json/b.yml"),
        "{}",
        f.message
    );
    // `a.json` and `a.json2/b.json` share a prefix, not a directory.
    let mut d = decls();
    d.push(decl("schema/a.yml", UidKind::Table, "dbo.a"));
    d.push(decl("schema/a.json2/b.yml", UidKind::Table, "dbo.b"));
    assert!(!codes(&run(&tree(), &d)).contains(&Code::PathCollision));
}

#[test]
fn different_paths_do_not_collide() {
    assert!(!codes(&run(&tree(), &decls())).contains(&Code::PathCollision));
}

#[test]
fn declaration_paths_equal_ignoring_case_collide() {
    let mut d = decls();
    d.push(decl("schema/DBO/customer.yml", UidKind::Table, "dbo.other"));
    let found = run(&tree(), &d);
    assert!(codes(&found).contains(&Code::CaseCollision), "{found:#?}");
}

#[test]
fn declarations_differing_in_case_and_extension_collide_on_their_ids_paths() {
    let mut d = decls();
    d.push(decl(
        "schema/DBO/customer.yaml",
        UidKind::Table,
        "dbo.other",
    ));
    let found = run(&tree(), &d);
    let f = found
        .iter()
        .find(|f| f.code == Code::CaseCollision)
        .unwrap();
    assert_eq!(
        f.message,
        ".pbps/ids/DBO/customer.json and .pbps/ids/dbo/customer.json differ only in case"
    );
}

#[test]
fn a_yml_and_a_yaml_in_one_directory_collide_on_one_ids_path_not_on_case() {
    let mut d = decls();
    d.push(decl(
        "schema/dbo/customer.yaml",
        UidKind::Table,
        "dbo.other",
    ));
    let codes = codes(&run(&tree(), &d));
    assert!(codes.contains(&Code::PathCollision));
    assert!(!codes.contains(&Code::CaseCollision));
}

#[test]
fn one_path_declared_once_is_not_a_case_collision() {
    assert!(!codes(&run(&tree(), &decls())).contains(&Code::CaseCollision));
}

#[test]
fn identity_paths_equal_ignoring_case_collide() {
    let mut ids = tree();
    ids.insert("DBO/customer.json".into(), ids["dbo/customer.json"].clone());
    let found = run(&ids, &decls());
    assert!(codes(&found).contains(&Code::CaseCollision), "{found:#?}");
}

/// `é` precomposed (NFC) and decomposed (NFD): one name to a file system that
/// normalises, two byte strings everywhere else.
const E_NFC: &str = "\u{e9}";
const E_NFD: &str = "e\u{301}";

/// The findings about folded spellings, the only ones these tests are about.
fn folding(found: &[Finding]) -> Vec<&Finding> {
    found
        .iter()
        .filter(|f| matches!(f.code, Code::CaseCollision | Code::NormalizationCollision))
        .collect()
}

fn with_pair(a: &str, b: &str) -> Vec<Finding> {
    let mut d = decls();
    d.push(decl(&format!("schema/{a}"), UidKind::Table, "dbo.a"));
    d.push(decl(&format!("schema/{b}"), UidKind::Table, "dbo.b"));
    run(&tree(), &d)
}

#[test]
fn declarations_differing_only_in_normalisation_are_a_normalization_collision() {
    let found = with_pair(&format!("{E_NFC}.yml"), &format!("{E_NFD}.yaml"));
    let [f] = folding(&found)[..] else {
        panic!("{found:#?}")
    };
    assert_eq!(f.code, Code::NormalizationCollision);
    assert_eq!(f.code.as_str(), "ids.normalization-collision");
    assert_eq!(f.remedy, "rename one");
    // Both spellings are named, told apart by the escaped combining mark.
    assert!(
        f.message.starts_with(
            "\".pbps/ids/e\\u{301}.json\" and \".pbps/ids/\u{e9}.json\" differ in Unicode normalisation"
        ),
        "{}",
        f.message
    );
}

#[test]
fn a_pair_differing_in_case_and_normalisation_is_a_normalization_collision() {
    let found = with_pair("\u{c9}.yml", &format!("{E_NFD}.yml"));
    let codes: Vec<Code> = folding(&found).iter().map(|f| f.code).collect();
    assert_eq!(codes, vec![Code::NormalizationCollision], "{found:#?}");
}

#[test]
fn neighbouring_names_that_no_file_system_joins_do_not_collide() {
    // A different letter, and a compatibility (not canonical) equivalent.
    for (a, b) in [
        (format!("{E_NFC}.yml"), "e.yml".to_owned()),
        ("\u{fb01}.yml".to_owned(), "fi.yml".to_owned()),
    ] {
        let found = with_pair(&a, &b);
        assert_eq!(folding(&found), Vec::<&Finding>::new(), "{a} {b}");
    }
}

#[test]
fn a_case_only_pair_is_still_a_case_collision_and_nothing_else() {
    let found = with_pair("Customer.yml", "customer.yml");
    let codes: Vec<Code> = folding(&found).iter().map(|f| f.code).collect();
    assert_eq!(codes, vec![Code::CaseCollision], "{found:#?}");
    // Case-only within one normalisation, beside a pair in the other: each
    // is told as what it is.
    let mut d = decls();
    for (i, yaml) in [
        format!("{E_NFC}.yml"),
        "\u{c9}.yml".to_owned(),
        format!("{E_NFD}.yaml"),
    ]
    .iter()
    .enumerate()
    {
        d.push(decl(
            &format!("schema/{yaml}"),
            UidKind::Table,
            &format!("dbo.t{i}"),
        ));
    }
    let found = run(&tree(), &d);
    let mut codes: Vec<Code> = folding(&found).iter().map(|f| f.code).collect();
    codes.sort();
    assert_eq!(
        codes,
        vec![Code::CaseCollision, Code::NormalizationCollision],
        "{found:#?}"
    );
}

/// `İ` (U+0130) and `I` with a combining dot above: canonically equivalent,
/// and both lowercase to `i` with the dot, so lowercase alone would call them
/// case-only.
const I_DOT: &str = "\u{130}";
const I_COMBINING: &str = "I\u{307}";

#[test]
fn a_canonically_equivalent_pair_whose_lowercase_forms_agree_is_a_normalization_collision() {
    assert!(!crate::ids_check::case_only(I_DOT, I_COMBINING));
    let found = with_pair(&format!("{I_DOT}.yml"), &format!("{I_COMBINING}.yaml"));
    let codes: Vec<Code> = folding(&found).iter().map(|f| f.code).collect();
    assert_eq!(codes, vec![Code::NormalizationCollision], "{found:#?}");
    // Negative: the lowercase spelling beside either is case-only.
    assert!(crate::ids_check::case_only(I_DOT, "i\u{307}"));
    assert!(!crate::ids_check::case_only("a", "a"));
}

#[test]
fn a_lowercase_class_with_two_forms_and_an_equivalent_pair_gives_one_of_each() {
    let mut d = decls();
    for (i, yaml) in [
        format!("{I_DOT}.yml"),
        format!("{I_COMBINING}.yaml"),
        "i\u{307}.yml".to_owned(),
    ]
    .iter()
    .enumerate()
    {
        d.push(decl(
            &format!("schema/{yaml}"),
            UidKind::Table,
            &format!("dbo.t{i}"),
        ));
    }
    let found = run(&tree(), &d);
    let mut codes: Vec<Code> = folding(&found).iter().map(|f| f.code).collect();
    codes.sort();
    assert_eq!(
        codes,
        vec![Code::CaseCollision, Code::NormalizationCollision],
        "{found:#?}"
    );
}

/// The collision codes of a run, the only ones the next tests are about.
fn collision_codes(found: &[Finding]) -> Vec<Code> {
    found
        .iter()
        .map(|f| f.code)
        .filter(|c| {
            matches!(
                c,
                Code::PathCollision | Code::CaseCollision | Code::NormalizationCollision
            )
        })
        .collect()
}

#[test]
fn a_file_and_a_directory_of_another_normalisation_are_a_normalization_collision() {
    let found = with_pair(&format!("{E_NFC}.yml"), &format!("{E_NFD}.json/b.yml"));
    assert_eq!(
        collision_codes(&found),
        vec![Code::NormalizationCollision],
        "{found:#?}"
    );
    let f = found
        .iter()
        .find(|f| f.code == Code::NormalizationCollision)
        .unwrap();
    assert_eq!(f.path, format!("schema/{E_NFC}.yml"));
    assert!(
        f.message.contains("\".pbps/ids/e\\u{301}.json/b.json\"")
            && f.message.contains(&format!("\".pbps/ids/{E_NFC}.json\""))
            && f.message.contains("on a file system that normalises names"),
        "{}",
        f.message
    );
}

#[test]
fn a_file_and_a_directory_of_another_case_are_a_case_collision() {
    let found = with_pair("a.yml", "A.json/b.yml");
    assert_eq!(
        collision_codes(&found),
        vec![Code::CaseCollision],
        "{found:#?}"
    );
    let f = only(
        found
            .into_iter()
            .filter(|f| f.code == Code::CaseCollision)
            .collect(),
        Code::CaseCollision,
    );
    assert_eq!(
        f.message,
        "schema/a.yml maps to .pbps/ids/a.json and schema/A.json/b.yml to \
         .pbps/ids/A.json/b.json: a file cannot also be the directory of another on a file \
         system that ignores case"
    );
}

#[test]
fn a_file_and_a_directory_of_one_spelling_stay_a_path_collision_only() {
    let found = with_pair("a.yml", "a.json/b.yml");
    assert_eq!(
        collision_codes(&found),
        vec![Code::PathCollision],
        "{found:#?}"
    );
    // Negative: a file and an unrelated directory.
    let found = with_pair("a.yml", "b.json/c.yml");
    assert_eq!(collision_codes(&found), vec![], "{found:#?}");
}

#[test]
fn the_portable_key_ignores_case_and_canonical_normalisation_only() {
    for name in [
        "Customer.json",
        &format!("{E_NFC}\u{c9}.json"),
        "\u{1e9b}\u{323}",
    ] {
        let key = portable_key(name);
        assert_eq!(portable_key(&key), key, "idempotent for {name:?}");
    }
    assert_eq!(portable_key(E_NFC), portable_key(E_NFD));
    assert_eq!(portable_key("\u{c9}"), portable_key(E_NFD));
    assert_eq!(portable_key("Dbo/Customer"), portable_key("dbo/customer"));
    assert_ne!(portable_key("e"), portable_key(E_NFC));
    assert_ne!(portable_key("\u{fb01}"), portable_key("fi"));
}

#[test]
fn conflict_markers_are_reported_and_name_the_file() {
    let t = tree();
    let text = format!("<<<<<<< ours\n{}", t["roles/app_reader.json"]);
    let f = only(
        run(&with("roles/app_reader.json", text), &decls()),
        Code::ConflictMarkers,
    );
    assert_eq!(f.path, ".pbps/ids/roles/app_reader.json");
}

#[test]
fn invalid_json_is_malformed() {
    let f = only(
        run(&with("roles/app_reader.json", "{".into()), &decls()),
        Code::Malformed,
    );
    assert!(
        f.message.starts_with(".pbps/ids/roles/app_reader.json"),
        "{}",
        f.message
    );
}

#[test]
fn a_section_without_its_end_entry_is_a_missing_sentinel() {
    let t = tree();
    let text = edit(
        &t["app/events.json"],
        "\"c_bbbbb1\": \"at\",\n\n    \"_end\": true\n",
        "\"c_bbbbb1\": \"at\"\n",
    );
    let f = only(
        run(&with("app/events.json", text), &decls()),
        Code::SentinelMissing,
    );
    assert_eq!(f.path, ".pbps/ids/app/events.json");
}

#[test]
fn another_layout_format_is_reported() {
    let t = tree();
    let text = edit(
        &t["roles/app_reader.json"],
        "\"format\": 1",
        "\"format\": 2",
    );
    only(
        run(&with("roles/app_reader.json", text), &decls()),
        Code::Format,
    );
}

#[test]
fn hand_edited_spacing_is_not_canonical_but_still_loads() {
    let t = tree();
    let text = edit(
        &t["roles/app_reader.json"],
        "\"format\": 1,\n",
        "\"format\": 1,\n\n\n",
    );
    let f = only(
        run(&with("roles/app_reader.json", text), &decls()),
        Code::NotCanonical,
    );
    assert_eq!(f.remedy, "pbps ids fmt");
}

#[test]
fn a_mapping_the_core_validator_refuses_is_reported_with_its_file() {
    // The rebuild's source must be a tombstone; t_aaaaaa is live.
    let t = tree();
    let text = edit(
        &t["dbo/orders.json"],
        "\"source\": {\"tables\": {\"t_dddddd\"",
        "\"source\": {\"tables\": {\"t_aaaaaa\"",
    );
    let f = only(
        run(&with("dbo/orders.json", text), &decls()),
        Code::InvalidMapping,
    );
    assert_eq!(f.path, ".pbps/ids/dbo/orders.json");
}

/// A blank drop or move reason is named in the file that holds the record,
/// with a remedy that removes it: writing a reason. `pbps ids resolve` and a
/// restore from git, the other invalid mappings' remedy, leave it (#3406).
#[test]
fn a_blank_reason_is_reported_in_its_file_with_a_remedy_that_writes_one() {
    let t = tree();
    for (path, from, record, uid) in [
        (
            "dbo/customer.json",
            "\"reason\": \"REG-2026-042 PII erasure\"",
            "drop",
            "c_aaaaa3",
        ),
        (
            "app/events.json",
            "\"reason\": \"backfill\"",
            "move",
            "t_bbbbb1",
        ),
    ] {
        let text = edit(&t[path], from, "\"reason\": \"  \"");
        let f = only(run(&with(path, text), &decls()), Code::InvalidMapping);
        assert_eq!(f.path, format!(".pbps/ids/{path}"), "{f:?}");
        assert_eq!(
            f.message,
            format!("the {record} recorded for {uid} has a blank reason")
        );
        assert!(f.remedy.starts_with("write a reason"), "{}", f.remedy);
        assert!(
            f.remedy
                .contains(&format!("the {record} recorded for {uid}")),
            "{}",
            f.remedy
        );
        assert!(!f.remedy.contains("ids resolve"), "{}", f.remedy);
    }
    // Negative: another invalid mapping keeps the remedy it had.
    let text = edit(
        &t["dbo/orders.json"],
        "\"source\": {\"tables\": {\"t_dddddd\"",
        "\"source\": {\"tables\": {\"t_aaaaaa\"",
    );
    let f = only(
        run(&with("dbo/orders.json", text), &decls()),
        Code::InvalidMapping,
    );
    assert_eq!(f.remedy, "`pbps ids resolve`, or restore the file from git");
}

#[test]
fn findings_come_back_sorted_and_all_of_them() {
    let mut ids = tree();
    ids.remove("dbo/customer.json");
    ids.insert("roles/app_reader.json".into(), "{".into());
    let found = run(&ids, &decls());
    let got = codes(&found);
    assert!(got.contains(&Code::YamlWithoutIds) && got.contains(&Code::Malformed));
    let keys: Vec<_> = found.iter().map(|f| (f.path.clone(), f.code)).collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
}

#[test]
fn a_malformed_file_does_not_hide_the_others_checks() {
    let mut d = decls();
    d[1].name = "app.other".into();
    let found = run(&with("roles/app_reader.json", "{".into()), &d);
    let got = codes(&found);
    assert!(
        got.contains(&Code::Malformed) && got.contains(&Code::NameMismatch),
        "{found:#?}"
    );
}

/// Models the splitter wrote from scratch must never trip a check, whatever
/// their shape: tables with and without columns and tombstones, roles, types.
#[test]
fn a_split_model_never_trips_any_check() {
    let (sample_ids, sample_placement) = sample();
    let mut models = vec![(sample_ids, sample_placement)];
    for tables in 0..4u32 {
        for columns in 0..4u32 {
            let mut ids = IdsFile::default();
            let mut placement = Placement::default();
            for t in 0..tables {
                let letter = char::from(b'a' + u8::try_from(t).unwrap());
                let tu: Uid = format!("t_{letter}{letter}{letter}{letter}{letter}{letter}")
                    .parse()
                    .unwrap();
                ids.tables
                    .insert(tu.clone(), format!("dbo.t{t}").parse().unwrap());
                placement.paths.insert(tu, format!("dbo/t{t}.json"));
                for c in 0..columns {
                    let cu: Uid = format!("c_{letter}{letter}{letter}{letter}{letter}{c}")
                        .parse()
                        .unwrap();
                    ids.columns
                        .insert(cu, format!("dbo.t{t}.col{c}").parse().unwrap());
                }
            }
            ids.validate().unwrap();
            models.push((ids, placement));
        }
    }
    for (ids, placement) in models {
        let files = split(&ids, &placement).unwrap();
        // One declaration per live file, named as the file says.
        let declared: Vec<Declaration> = files
            .iter()
            .filter_map(|(rel, text)| {
                let file = parse(rel, text).unwrap();
                file.dropped.is_none().then(|| {
                    let yaml = format!("schema/{}", rel.replace(".json", ".yml"));
                    decl(&yaml, file.uid.kind(), &name_of(&file))
                })
            })
            .collect();
        assert_eq!(run(&files, &declared), vec![], "{files:#?}");
    }
}

// ---------------------------------------------- the mirror at the limit ---

fn yml(stem_len: usize) -> String {
    format!("schema/dbo/{}.yml", "x".repeat(stem_len))
}

#[test]
fn a_yml_declaration_at_255_bytes_has_a_256_byte_mirror_and_is_too_long() {
    let yaml = yml(251);
    assert_eq!(yaml.rsplit('/').next().unwrap().len(), 255);
    let Mirror::TooLong(e) = mirrored(LAYOUT, &yaml) else {
        panic!("a 256-byte mirror must not be offered");
    };
    assert_eq!((e.needs, e.excess()), (256, 1));
    let found = run(&BTreeMap::new(), &[decl(&yaml, UidKind::Table, "dbo.x")]);
    let f = only(found, Code::NameTooLong);
    assert_eq!(f.path, yaml);
    assert_eq!(
        f.message,
        format!(
            "the identity file for {yaml} would have a name of 256 {NAME_UNIT}, over the limit of 255"
        )
    );
    assert_eq!(
        f.remedy,
        "shorten the declaration's file name by at least 1"
    );
}

#[test]
fn the_remedy_counts_how_much_shorter_the_name_has_to_be() {
    let Mirror::TooLong(e) = mirrored(LAYOUT, &yml(260)) else {
        panic!("too long")
    };
    assert_eq!(
        e.remedy(),
        "shorten the declaration's file name by at least 10"
    );
}

#[test]
fn a_yml_stem_of_250_bytes_mirrors_to_exactly_the_limit_and_fits() {
    let yaml = yml(250);
    assert_eq!(
        mirrored(LAYOUT, &yaml),
        Mirror::Fits(format!("dbo/{}.json", "x".repeat(250)))
    );
    assert_eq!(
        run(&BTreeMap::new(), &[decl(&yaml, UidKind::Table, "dbo.x")])
            .iter()
            .filter(|f| f.code == Code::NameTooLong)
            .count(),
        0
    );
}

#[test]
fn a_yaml_declaration_never_grows_by_mirroring() {
    // `.yaml` and `.json` are the same length: a 255-byte `.yaml` name fits.
    let yaml = format!("schema/dbo/{}.yaml", "x".repeat(250));
    assert_eq!(yaml.rsplit('/').next().unwrap().len(), 255);
    assert!(matches!(mirrored(LAYOUT, &yaml), Mirror::Fits(_)));
}

#[test]
fn a_file_that_is_not_a_declaration_is_not_called_too_long() {
    let long = format!("schema/dbo/{}.txt", "x".repeat(300));
    assert_eq!(mirrored(LAYOUT, &long), Mirror::NotDeclaration);
    assert_eq!(
        mirrored(LAYOUT, &format!("elsewhere/{}.yml", "x".repeat(300))),
        Mirror::NotDeclaration
    );
    assert_eq!(mirrored(LAYOUT, "schema/.yml"), Mirror::NotDeclaration);
}

#[test]
fn only_the_last_component_counts_toward_the_limit() {
    // A long directory path with a short name is a short file name.
    let dir = "d".repeat(200);
    let yaml = format!("schema/{dir}/{dir}/t.yml");
    assert_eq!(
        mirrored(LAYOUT, &yaml),
        Mirror::Fits(format!("{dir}/{dir}/t.json"))
    );
}

#[test]
fn a_too_long_declaration_is_reported_once_and_not_also_as_missing_its_file() {
    let yaml = yml(251);
    let found = run(&BTreeMap::new(), &[decl(&yaml, UidKind::Table, "dbo.x")]);
    assert_eq!(codes(&found), vec![Code::NameTooLong], "{found:#?}");
}

#[test]
fn a_name_is_counted_in_the_file_systems_unit() {
    // `é` is 2 bytes and 1 UTF-16 code unit; `😀` is 4 bytes and 2.
    #[cfg(not(windows))]
    assert_eq!((name_len("aé😀"), name_len("a")), (7, 1));
    #[cfg(windows)]
    assert_eq!((name_len("aé😀"), name_len("a")), (4, 1));
}

#[test]
fn a_non_ascii_stem_is_measured_in_the_file_systems_unit_not_in_characters() {
    // 126 two-byte characters + ".json" = 257 bytes, but 131 UTF-16 units.
    let yaml = format!("schema/dbo/{}.yml", "é".repeat(126));
    let verdict = mirrored(LAYOUT, &yaml);
    #[cfg(not(windows))]
    assert!(matches!(verdict, Mirror::TooLong(_)), "{verdict:?}");
    #[cfg(windows)]
    assert!(matches!(verdict, Mirror::Fits(_)), "{verdict:?}");
}
