use pbps_load::{DatabaseDirs, ProjectLoadError, load_databases};
use pbps_model::ids_tree::{self, Placement};
use pbps_model::{DatabaseMap, DatabaseName, IdsFile, UidKind};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};
/// The declarations root, with the identity trees beside it (`<root>.ids`),
/// not inside it: the loader refuses any other entry in the root.
struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "pbps-load-a1-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn trees(&self) -> PathBuf {
        self.0.with_extension("ids")
    }
    fn paths(&self) -> DatabaseMap<DatabaseDirs> {
        DatabaseMap::new(["alpha", "beta"].map(|name| {
            let schema_dir = self.0.join(name);
            std::fs::create_dir(&schema_dir).unwrap();
            (
                name.parse().unwrap(),
                DatabaseDirs {
                    schema_dir,
                    ids_dir: self.trees().join(name),
                },
            )
        }))
        .unwrap()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_dir_all(self.trees());
    }
}
fn db(name: &str) -> DatabaseName {
    name.parse().unwrap()
}
fn schema_dir<'a>(paths: &'a DatabaseMap<DatabaseDirs>, name: &str) -> &'a Path {
    &paths.get(&db(name)).unwrap().schema_dir
}
fn declaration() -> &'static str {
    "table: dbo.same\ncolumns:\n  id: {type: int}\n"
}
fn identities(uid: &str) -> IdsFile {
    IdsFile {
        tables: [(uid.parse().unwrap(), "dbo.same".parse().unwrap())].into(),
        ..Default::default()
    }
}
/// `ids` as the database's identity tree, replacing any tree it had: each
/// table and extension in a file named after its uid.
fn write_ids(paths: &DatabaseMap<DatabaseDirs>, name: &str, ids: &IdsFile) {
    let dir = &paths.get(&db(name)).unwrap().ids_dir;
    let _ = std::fs::remove_dir_all(dir);
    let placement = Placement {
        paths: ids
            .tables
            .keys()
            .chain(ids.extensions.keys())
            .map(|uid| (uid.clone(), format!("{uid}.json")))
            .collect(),
        ..Default::default()
    };
    for (rel, text) in ids_tree::split(ids, &placement).unwrap() {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

#[test]
fn equal_names_load_into_distinct_schema_source_and_identity_views() {
    let dir = Dir::new();
    let paths = dir.paths();
    for (_, path) in paths.iter() {
        std::fs::write(path.schema_dir.join("table.yml"), declaration()).unwrap();
    }
    write_ids(&paths, "alpha", &identities("t_aaaaaa"));
    write_ids(&paths, "beta", &identities("t_bbbbbb"));
    let mut loaded = load_databases(&paths).unwrap();
    assert_eq!(
        loaded.schemas().get(&db("alpha")),
        loaded.schemas().get(&db("beta"))
    );
    assert_ne!(
        loaded.ids().get(&db("alpha")),
        loaded.ids().get(&db("beta"))
    );
    assert_ne!(
        loaded.loaded().get(&db("alpha")).unwrap().sources,
        loaded.loaded().get(&db("beta")).unwrap().sources
    );
    let fresh = loaded.reservations().allocate(UidKind::Table);
    assert_ne!(fresh, "t_aaaaaa".parse().unwrap());
    assert_ne!(fresh, "t_bbbbbb".parse().unwrap());
    assert!(loaded.reservations().contains(&fresh));
}

#[test]
fn a_duplicate_inside_one_database_still_refuses_without_merging_the_others() {
    let dir = Dir::new();
    let paths = dir.paths();
    let alpha = schema_dir(&paths, "alpha");
    std::fs::write(alpha.join("one.yml"), declaration()).unwrap();
    std::fs::write(alpha.join("two.yml"), declaration()).unwrap();
    let ProjectLoadError::Declarations { database, errors } = load_databases(&paths).unwrap_err()
    else {
        panic!("the declarations must refuse")
    };
    assert_eq!(database, db("alpha"));
    assert!(!errors.is_empty());
}

#[test]
fn missing_ids_are_new_but_empty_malformed_and_unreadable_ids_are_errors() {
    let dir = Dir::new();
    let paths = dir.paths();
    assert!(load_databases(&paths).is_ok());
    let tree = &paths.get(&db("alpha")).unwrap().ids_dir;
    std::fs::create_dir_all(tree).unwrap();
    let file = tree.join("t.json");
    for bytes in [Vec::new(), b"not json".to_vec(), vec![0xff]] {
        std::fs::write(&file, bytes).unwrap();
        assert!(load_databases(&paths).is_err());
    }
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::write(file.join("inner.txt"), "x").unwrap();
    assert!(load_databases(&paths).is_err());
}

#[test]
fn a_cross_file_uid_collision_refuses_before_exposing_an_allocator() {
    let dir = Dir::new();
    let paths = dir.paths();
    for name in ["alpha", "beta"] {
        write_ids(&paths, name, &identities("t_aaaaaa"));
    }
    let error = load_databases(&paths).unwrap_err().to_string();
    assert!(error.contains("alpha") && error.contains("beta") && error.contains("t_aaaaaa"));
    write_ids(&paths, "beta", &identities("t_bbbbbb"));
    assert!(load_databases(&paths).is_ok());
}

#[test]
fn loose_declarations_and_undeclared_directories_are_not_silently_ignored() {
    let dir = Dir::new();
    let paths = dir.paths();
    std::fs::write(dir.0.join("old.yml"), declaration()).unwrap();
    assert!(load_databases(&paths).is_err());
    std::fs::remove_file(dir.0.join("old.yml")).unwrap();
    std::fs::create_dir(dir.0.join("unlisted")).unwrap();
    assert!(load_databases(&paths).is_err());
}

#[cfg(unix)]
#[test]
fn database_directory_aliases_and_escapes_and_dangling_ids_refuse() {
    use std::os::unix::fs::symlink;
    let dir = Dir::new();
    let paths = dir.paths();
    let (alpha, beta) = (schema_dir(&paths, "alpha"), schema_dir(&paths, "beta"));
    std::fs::remove_dir(beta).unwrap();
    symlink(alpha, beta).unwrap();
    assert!(load_databases(&paths).is_err());
    std::fs::remove_file(beta).unwrap();
    let outside = Dir::new();
    symlink(&outside.0, beta).unwrap();
    assert!(load_databases(&paths).is_err());
    std::fs::remove_file(beta).unwrap();
    std::fs::create_dir(beta).unwrap();
    std::fs::create_dir_all(dir.trees()).unwrap();
    symlink(dir.0.join("missing"), dir.trees().join("alpha")).unwrap();
    assert!(load_databases(&paths).is_err());
}

#[test]
fn rename_intent_is_kept_in_its_database_and_cannot_name_another_database() {
    let dir = Dir::new();
    let paths = dir.paths();
    let text = "table: dbo.same\nrenamed_from: dbo.old\ncolumns:\n  id: {type: int}\n";
    for (_, path) in paths.iter() {
        std::fs::write(path.schema_dir.join("table.yml"), text).unwrap();
    }
    let loaded = load_databases(&paths).unwrap();
    let alpha = loaded.loaded().get(&db("alpha")).unwrap();
    let beta = loaded.loaded().get(&db("beta")).unwrap();
    assert!(!alpha.intents.is_empty());
    assert_eq!(alpha.intents, beta.intents);
    assert_ne!(alpha.sources, beta.sources);
    std::fs::write(
        schema_dir(&paths, "alpha").join("table.yml"),
        text.replace("dbo.old", "beta.dbo.old"),
    )
    .unwrap();
    let ProjectLoadError::Declarations { database, .. } = load_databases(&paths).unwrap_err()
    else {
        panic!("cross-database rename must refuse")
    };
    assert_eq!(database, db("alpha"));
}

#[cfg(unix)]
#[test]
fn nested_cross_database_directory_links_are_refused() {
    use std::os::unix::fs::symlink;
    let dir = Dir::new();
    let paths = dir.paths();
    let alpha = schema_dir(&paths, "alpha");
    let beta = schema_dir(&paths, "beta");
    std::fs::write(beta.join("table.yml"), declaration()).unwrap();
    symlink("../beta", alpha.join("imported")).unwrap();
    let error = load_databases(&paths).unwrap_err();
    assert!(matches!(error, ProjectLoadError::Layout(_)));
    assert!(error.to_string().contains("alpha"));
}

#[cfg(unix)]
#[test]
fn nested_cross_database_declaration_links_are_refused() {
    use std::os::unix::fs::symlink;
    let dir = Dir::new();
    let paths = dir.paths();
    let alpha = schema_dir(&paths, "alpha");
    let beta = schema_dir(&paths, "beta");
    std::fs::write(beta.join("table.yml"), declaration()).unwrap();
    symlink("../beta/table.yml", alpha.join("imported.yaml")).unwrap();
    let error = load_databases(&paths).unwrap_err();
    assert!(matches!(error, ProjectLoadError::Layout(_)));
    assert!(error.to_string().contains("alpha"));
}

#[test]
fn regular_nested_declarations_keep_database_ownership_and_source_paths() {
    let dir = Dir::new();
    let paths = dir.paths();
    for (database, path) in paths.iter() {
        let nested = path.schema_dir.join("tables/nested");
        std::fs::create_dir_all(&nested).unwrap();
        let table_name = ["dbo.only_", database.raw()].concat();
        std::fs::write(
            nested.join("table.yaml"),
            declaration().replace("dbo.same", &table_name),
        )
        .unwrap();
    }
    let loaded = load_databases(&paths).unwrap();
    for (database, path) in paths.iter() {
        let own = loaded.loaded().get(database).unwrap();
        assert_eq!(own.schema.tables.len(), 1);
        let table_name = ["dbo.only_", database.raw()].concat();
        assert!(own.schema.tables.contains_key(&table_name.parse().unwrap()));
        assert_eq!(own.sources.len(), 1);
        assert_eq!(
            own.sources.values().next().unwrap(),
            &path.schema_dir.join("tables/nested/table.yaml")
        );
    }
}

#[cfg(unix)]
#[test]
fn nested_directory_aliases_refuse_even_when_the_target_is_empty() {
    use std::os::unix::fs::symlink;
    let dir = Dir::new();
    let paths = dir.paths();
    let alpha = schema_dir(&paths, "alpha");
    std::fs::create_dir(alpha.join("empty")).unwrap();
    symlink("empty", alpha.join("alias")).unwrap();
    assert!(matches!(
        load_databases(&paths),
        Err(ProjectLoadError::Layout(_))
    ));
}

#[cfg(unix)]
#[test]
fn nested_directory_cycles_refuse_before_declaration_traversal() {
    use std::os::unix::fs::symlink;
    let dir = Dir::new();
    let paths = dir.paths();
    symlink(".", schema_dir(&paths, "alpha").join("cycle")).unwrap();
    assert!(matches!(
        load_databases(&paths),
        Err(ProjectLoadError::Layout(_))
    ));
}

#[cfg(unix)]
#[test]
fn declaration_file_links_within_the_database_keep_ownership() {
    use std::os::unix::fs::symlink;
    let dir = Dir::new();
    let paths = dir.paths();
    let alpha = schema_dir(&paths, "alpha");
    let beta = schema_dir(&paths, "beta");
    std::fs::write(alpha.join("definition.txt"), declaration()).unwrap();
    std::fs::write(beta.join("notes.txt"), "not a declaration").unwrap();
    symlink("definition.txt", alpha.join("table.yml")).unwrap();
    symlink("../beta/notes.txt", alpha.join("notes.md")).unwrap();
    let loaded = load_databases(&paths).unwrap();
    assert_eq!(
        loaded
            .loaded()
            .get(&db("alpha"))
            .unwrap()
            .schema
            .tables
            .len(),
        1
    );
    assert!(
        loaded
            .loaded()
            .get(&db("beta"))
            .unwrap()
            .schema
            .tables
            .is_empty()
    );
    assert_eq!(
        loaded
            .loaded()
            .get(&db("alpha"))
            .unwrap()
            .sources
            .values()
            .next()
            .unwrap(),
        &alpha.join("table.yml")
    );
}

#[cfg(unix)]
#[test]
fn flat_directory_links_keep_the_existing_loader_behavior() {
    use std::os::unix::fs::symlink;
    let flat = Dir::new();
    let external = Dir::new();
    std::fs::write(external.0.join("table.yml"), declaration()).unwrap();
    symlink(&external.0, flat.0.join("imported")).unwrap();
    assert_eq!(
        pbps_load::load_schema_dir(&flat.0)
            .unwrap()
            .schema
            .tables
            .len(),
        1
    );
}

#[test]
fn declared_extensions_and_held_identities_stay_in_their_database() {
    let dir = Dir::new();
    let paths = dir.paths();
    for (name, uid, schema, version) in [
        ("alpha", "e_aaaaaa", "ext", "1.4"),
        ("beta", "e_bbbbbb", "other", "1.6"),
    ] {
        std::fs::write(
            schema_dir(&paths, name).join("package.yml"),
            format!("extension: package\nschema: {schema}\nversion: '{version}'\n"),
        )
        .unwrap();
        write_ids(
            &paths,
            name,
            &IdsFile {
                extensions: [(uid.parse().unwrap(), "package".into())].into(),
                ..Default::default()
            },
        );
    }
    let mut project = load_databases(&paths).unwrap();
    assert_eq!(
        project
            .loaded()
            .get(&db("alpha"))
            .unwrap()
            .schema
            .extensions["package"]
            .schema,
        "ext"
    );
    assert_eq!(
        project.loaded().get(&db("beta")).unwrap().schema.extensions["package"].version,
        "1.6"
    );
    for (name, uid) in [("alpha", "e_aaaaaa"), ("beta", "e_bbbbbb")] {
        assert_eq!(
            project
                .ids()
                .get(&db(name))
                .unwrap()
                .extension_uid(&"package".into()),
            Some(&uid.parse().unwrap())
        );
        assert!(project.reservations().contains(&uid.parse().unwrap()));
    }
    write_ids(
        &paths,
        "beta",
        &project.ids().get(&db("alpha")).unwrap().clone(),
    );
    let error = load_databases(&paths).unwrap_err().to_string();
    for name in ["alpha", "beta", "e_aaaaaa"] {
        assert!(error.contains(name), "{error}");
    }
}

#[test]
fn a_databases_identities_are_read_from_its_own_tree() {
    let dir = Dir::new();
    let paths = dir.paths();
    for (name, dirs) in paths.iter() {
        std::fs::write(dirs.schema_dir.join("t.yml"), declaration()).unwrap();
        let uid = if name.raw() == "alpha" {
            "t_aaaaaa"
        } else {
            "t_bbbbbb"
        };
        write_ids(&paths, name.raw(), &identities(uid));
    }
    let loaded = load_databases(&paths).unwrap();
    for (name, uid) in [("alpha", "t_aaaaaa"), ("beta", "t_bbbbbb")] {
        let ids = loaded.ids().get(&db(name)).unwrap();
        assert_eq!(
            ids.tables
                .keys()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            [uid]
        );
    }
}

/// The single identity file is no longer read (#3406): one left in a
/// database's directory is neither its identities nor a refusal. A tree that
/// is absent, or present but empty, is a database with no identities yet.
#[test]
fn a_schema_ids_json_in_a_database_directory_is_not_read() {
    let dir = Dir::new();
    let paths = dir.paths();
    for (_, dirs) in paths.iter() {
        std::fs::write(dirs.schema_dir.join("t.yml"), declaration()).unwrap();
    }
    std::fs::write(
        schema_dir(&paths, "alpha").join("schema.ids.json"),
        serde_json::to_string(&identities("t_aaaaaa")).unwrap(),
    )
    .unwrap();
    let loaded = load_databases(&paths).unwrap();
    assert!(loaded.ids().get(&db("alpha")).unwrap().tables.is_empty());
    std::fs::create_dir_all(dir.trees().join("beta")).unwrap();
    let loaded = load_databases(&paths).unwrap();
    assert!(loaded.ids().get(&db("beta")).unwrap().tables.is_empty());
    // Negative: beside the leftover file, the tree is what is read.
    write_ids(&paths, "alpha", &identities("t_cccccc"));
    let loaded = load_databases(&paths).unwrap();
    assert_eq!(
        loaded
            .ids()
            .get(&db("alpha"))
            .unwrap()
            .table_uid(&"dbo.same".parse().unwrap()),
        Some(&"t_cccccc".parse().unwrap())
    );
}

#[test]
fn a_damaged_or_unexpected_tree_entry_is_refused_not_skipped() {
    let dir = Dir::new();
    let databases = dir.paths();
    for (_, dirs) in databases.iter() {
        std::fs::write(dirs.schema_dir.join("t.yml"), declaration()).unwrap();
    }
    let alpha = dir.trees().join("alpha");
    write_ids(&databases, "alpha", &identities("t_aaaaaa"));
    std::fs::write(alpha.join("notes.txt"), "x").unwrap();
    let error = load_databases(&databases).unwrap_err().to_string();
    assert!(error.contains("notes.txt"), "{error}");
    std::fs::remove_file(alpha.join("notes.txt")).unwrap();
    std::fs::write(alpha.join("t_aaaaaa.json"), "{").unwrap();
    assert!(matches!(
        load_databases(&databases),
        Err(ProjectLoadError::Identities { .. })
    ));
}

#[cfg(unix)]
#[test]
fn a_symlink_or_file_in_place_of_the_tree_directory_is_refused_not_read_as_absent() {
    let dir = Dir::new();
    let databases = dir.paths();
    for (_, dirs) in databases.iter() {
        std::fs::write(dirs.schema_dir.join("t.yml"), declaration()).unwrap();
    }
    let trees = dir.trees();
    std::fs::create_dir_all(&trees).unwrap();
    let alpha = trees.join("alpha");
    // Dangling: read_dir says NotFound, which must not pass for "no tree".
    std::os::unix::fs::symlink(trees.join("gone"), &alpha).unwrap();
    let error = load_databases(&databases).unwrap_err().to_string();
    assert!(error.contains("not a directory"), "{error}");
    // A live link is refused the same way.
    std::fs::remove_file(&alpha).unwrap();
    std::fs::create_dir(trees.join("real")).unwrap();
    std::os::unix::fs::symlink(trees.join("real"), &alpha).unwrap();
    let error = load_databases(&databases).unwrap_err().to_string();
    assert!(error.contains("not a directory"), "{error}");
    // So is a plain file.
    std::fs::remove_file(&alpha).unwrap();
    std::fs::write(&alpha, "x").unwrap();
    assert!(load_databases(&databases).is_err());
    // Negative: with nothing there at all the database simply has no tree.
    std::fs::remove_file(&alpha).unwrap();
    assert!(load_databases(&databases).is_ok());
}

/// The entries inside the tree, not only the directory itself: a link named
/// like an identity file must not read as the file it points at (or as nothing
/// when it points nowhere), because the tree is the project's whole identity.
#[cfg(unix)]
#[test]
fn a_symlink_among_the_tree_entries_is_refused_live_dangling_or_to_a_directory() {
    use std::os::unix::fs::symlink;
    let dir = Dir::new();
    let tree = dir.0.join("tree");
    std::fs::create_dir_all(tree.join("nested")).unwrap();
    std::fs::write(tree.join("a.json"), "a").unwrap();
    std::fs::write(tree.join("nested/b.json"), "b").unwrap();
    // Negative: the plain tree reads, nested files by their relative path.
    let files = pbps_load::read_ids_tree(&tree).unwrap();
    assert_eq!(
        files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["a.json", "nested/b.json"]
    );
    for (name, make) in [
        ("live.json", tree.join("a.json")),
        ("dangling.json", dir.0.join("gone")),
        ("directory.json", tree.join("nested")),
    ] {
        let link = tree.join("nested").join(name);
        symlink(&make, &link).unwrap();
        let error = pbps_load::read_ids_tree(&tree).unwrap_err().to_string();
        assert!(
            error.contains(name) && error.contains("is not a directory or"),
            "{name}: {error}"
        );
        std::fs::remove_file(&link).unwrap();
        assert!(
            pbps_load::read_ids_tree(&tree).is_ok(),
            "{name}: removing the link restores the read"
        );
    }
}
