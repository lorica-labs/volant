// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::Path;

use super::artifact::Tarball;
use super::build::Source;

fn tree(dir: &Path, galaxy: &str) {
    std::fs::create_dir_all(dir.join("plugins/modules")).expect("made");
    std::fs::create_dir_all(dir.join(".git")).expect("made");
    std::fs::create_dir_all(dir.join("tests/output")).expect("made");
    std::fs::write(dir.join("galaxy.yml"), galaxy).expect("written");
    std::fs::write(dir.join("README.md"), "# demo — é\n").expect("written");
    std::fs::write(dir.join("plugins/modules/x.py"), "print(1)\n").expect("written");
    std::fs::write(dir.join("plugins/modules/x.pyc"), "compiled").expect("written");
    std::fs::write(dir.join(".git/HEAD"), "ref").expect("written");
    std::fs::write(dir.join("tests/output/log"), "out").expect("written");
    std::fs::write(dir.join("notes.txt"), "kept out").expect("written");
}

const GALAXY: &str = "namespace: acme\nname: demo\nversion: 1.0.0\nreadme: README.md\nauthors: [Zoë]\nbuild_ignore: ['*.txt']\n";

#[test]
fn the_same_tree_builds_to_the_same_bytes() {
    let dir = tempfile::tempdir().expect("a directory");
    let src = dir.path().join("src");
    tree(&src, GALAXY);
    let source = Source::read(&src).expect("a source");
    let first = source.build(dir.path(), false, 0).expect("built");
    let bytes = std::fs::read(&first).expect("read");
    let again = source.build(dir.path(), true, 0).expect("built again");
    assert_eq!(std::fs::read(again).expect("read"), bytes);
}

/// The ignore list of the reference, `build_ignore`, and the manifests themselves are left out;
/// the built tarball installs.
#[test]
fn a_build_leaves_out_what_the_reference_leaves_out() {
    let dir = tempfile::tempdir().expect("a directory");
    let src = dir.path().join("src");
    tree(&src, GALAXY);
    let built = Source::read(&src)
        .expect("a source")
        .build(dir.path(), false, 0)
        .expect("built");
    let (tarball, meta) = Tarball::open(&built.display().to_string()).expect("opens");
    assert_eq!(
        (meta.fqcn().as_str(), meta.version.as_str()),
        ("acme.demo", "1.0.0")
    );
    let dest = dir.path().join("cols/ansible_collections/acme/demo");
    tarball.install(&dest).expect("installs");
    let files: crate::value::Value =
        serde_json::from_slice(&std::fs::read(dest.join("FILES.json")).expect("read"))
            .expect("json");
    let names: Vec<&str> = files["files"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|e| e["name"].as_str().expect("a name"))
        .collect();
    assert_eq!(
        names,
        [
            ".",
            "README.md",
            "plugins",
            "plugins/modules",
            "plugins/modules/x.py",
            "tests"
        ]
    );
}

/// `json.dumps` escapes every character outside ASCII and indents by one space.
#[test]
fn the_manifest_is_written_as_python_writes_it() {
    let dir = tempfile::tempdir().expect("a directory");
    let src = dir.path().join("src");
    tree(&src, GALAXY);
    let dest = dir.path().join("cols/ansible_collections/acme/demo");
    Source::read(&src)
        .expect("a source")
        .install(&dest, 0)
        .expect("installed");
    let manifest = std::fs::read_to_string(dest.join("MANIFEST.json")).expect("read");
    assert!(
        manifest.starts_with("{\n \"collection_info\": {\n  \"namespace\": \"acme\",\n"),
        "{manifest}"
    );
    assert!(manifest.contains("\"Zo\\u00eb\""), "{manifest}");
    assert!(manifest.contains("\"license_file\": null"), "{manifest}");
    assert!(manifest.contains("\"tags\": []"), "{manifest}");
    assert!(!dest.join("notes.txt").exists());
}

#[test]
fn a_galaxy_yml_without_a_required_key_is_refused() {
    let dir = tempfile::tempdir().expect("a directory");
    tree(dir.path(), "namespace: acme\nname: demo\nversion: 1.0.0\n");
    let failure = Source::read(dir.path()).err().expect("refused");
    assert!(
        failure
            .message
            .ends_with("is missing the following mandatory keys: authors, readme"),
        "{}",
        failure.message
    );
}

/// As `tarfile` writes them, a directory's name ends with `/`, one over the header's 100 bytes
/// too, and no other name does.
#[test]
fn a_directory_entry_ends_with_a_slash() {
    let dir = tempfile::tempdir().expect("a directory");
    let src = dir.path().join("src");
    tree(&src, GALAXY);
    let long = "d".repeat(120);
    std::fs::create_dir(src.join("plugins").join(&long)).expect("made");
    let built = Source::read(&src)
        .expect("a source")
        .build(dir.path(), false, 0)
        .expect("built");
    let file = std::fs::File::open(built).expect("opens");
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let mut seen = Vec::new();
    for entry in archive.entries().expect("entries") {
        let entry = entry.expect("an entry");
        let name = String::from_utf8(entry.path_bytes().into_owned()).expect("UTF-8");
        let directory = entry.header().entry_type() == tar::EntryType::Directory;
        assert_eq!(name.ends_with('/'), directory, "{name}");
        seen.push(name);
    }
    for name in ["plugins/", "plugins/modules/", &format!("plugins/{long}/")] {
        assert!(seen.iter().any(|n| n == name), "{name}: {seen:?}");
    }
}

#[cfg(unix)]
#[test]
fn an_executable_keeps_its_bit_and_a_link_inside_stays_a_link() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().expect("a directory");
    let src = dir.path().join("src");
    tree(&src, GALAXY);
    let script = src.join("plugins/modules/x.py");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    std::os::unix::fs::symlink("modules/x.py", src.join("plugins/y.py")).expect("linked");
    let built = Source::read(&src)
        .expect("a source")
        .build(dir.path(), false, 0)
        .expect("built");
    let (tarball, _) = Tarball::open(&built.display().to_string()).expect("opens");
    let dest = dir.path().join("cols/ansible_collections/acme/demo");
    tarball.install(&dest).expect("installs");
    let mode = std::fs::metadata(dest.join("plugins/modules/x.py"))
        .expect("there")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
    assert_eq!(
        std::fs::read_link(dest.join("plugins/y.py")).expect("a link"),
        Path::new("modules/x.py")
    );
}

/// The reference's messages for a version that is not SemVer, by what it loads as.
#[rstest::rstest]
#[case::float("1.0", "'n.c:1.0': 1.0 (<class 'float'>). A SemVer")]
#[case::text("'1.0'", "'n.c:1.0': 1.0 (<class 'str'>). A SemVer")]
#[case::list("['1.0.0']", "'n.c:['1.0.0']'. A SemVer")]
#[case::map("{broken: version}", "'n.c:{'broken': 'version'}'. A SemVer")]
fn a_version_that_is_not_semver_is_refused(#[case] version: &str, #[case] said: &str) {
    let dir = tempfile::tempdir().expect("a directory");
    std::fs::write(
        dir.path().join("galaxy.yml"),
        format!("namespace: n\nname: c\nversion: {version}\nreadme: R\nauthors: [a]\n"),
    )
    .expect("written");
    let error = Source::read(dir.path())
        .expect("read")
        .check_version()
        .unwrap_err();
    assert!(
        error
            .message
            .starts_with(&format!("Invalid version found for the collection {said}")),
        "{}",
        error.message
    );
}

/// A collection in its installed form has no `galaxy.yml`: its `MANIFEST.json` says what it is.
#[test]
fn an_installed_collection_reads_from_its_manifest() {
    let dir = tempfile::tempdir().expect("a directory");
    std::fs::write(
        dir.path().join("MANIFEST.json"),
        r#"{"collection_info": {"namespace": "n", "name": "c", "version": "1.2.3"}}"#,
    )
    .expect("written");
    let source = Source::read(dir.path()).expect("read");
    assert_eq!(source.fqcn(), "n.c");
    assert_eq!(source.version(), "1.2.3");
    assert!(source.check_version().is_ok());
    assert!(source.dependencies().is_empty());
}

const MANIFEST: &str =
    "namespace: acme\nname: demo\nversion: 1.0.0\nreadme: README.md\nauthors: [a]\nmanifest: ";

/// The files each set of directives leaves, as ansible-core 2.22.1 lists them.
#[rstest::rstest]
#[case::defaults("null", &["README.md", "notes.txt", "plugins/modules/x.py"])]
#[case::excluded("{directives: [exclude README.md, global-exclude m.?, prune plugins]}", &["notes.txt"])]
#[case::grafted(
    "{omit_default_directives: true, directives: [graft plugins, 'global-exclude *.py[c]', recursive-include tests o*/l?g]}",
    &["plugins/modules/x.py", "tests/output/log"]
)]
#[case::outside("{omit_default_directives: true, directives: [include ../* /etc/hostname]}", &[])]
fn manifest_directives_pick_the_files(#[case] manifest: &str, #[case] files: &[&str]) {
    let dir = tempfile::tempdir().expect("a directory");
    let src = dir.path().join("src");
    tree(&src, &format!("{MANIFEST}{manifest}\n"));
    let dest = dir.path().join("installed");
    Source::read(&src)
        .expect("a source")
        .install(&dest, 0)
        .expect("installed");
    let listed = std::fs::read_to_string(dest.join("FILES.json")).expect("read");
    let listed: serde_json::Value = serde_json::from_str(&listed).expect("JSON");
    let named = |kind: &str| -> Vec<String> {
        listed["files"]
            .as_array()
            .expect("a list")
            .iter()
            .filter(|f| f["ftype"] == kind)
            .map(|f| f["name"].as_str().expect("a name").to_string())
            .collect()
    };
    assert_eq!(named("file"), files);
    // `.` is listed a second time as soon as a file is, as the reference writes it.
    let dots = named("dir").iter().filter(|n| *n == ".").count();
    assert_eq!(dots, 1 + usize::from(!files.is_empty()));
}

#[rstest::rstest]
#[case("{directives: ['']}", "Invalid manifest directive: empty directive")]
#[case(
    "{directives: [bogus x]}",
    "Invalid manifest directive: unknown action 'bogus'"
)]
#[case(
    "{directives: [graft]}",
    "Invalid manifest directive: 'graft' expects a single <dir_pattern>"
)]
#[case(
    "{directives: [recursive-include a]}",
    "Invalid manifest directive: 'recursive-include' expects <dir> <pattern1> <pattern2> ..."
)]
#[case("{directives: ['include a[.]b']}", "does not support a '.' inside []")]
#[case(
    "{directives: abc}",
    "\"manifest.directives\" must be a list, got: str"
)]
#[case("{omit_default_directives: true}", "but no directives were defined")]
#[case("{foo: 1}", "got an unexpected keyword argument 'foo'")]
#[case("abc", "argument after ** must be a mapping, not str")]
fn a_wrong_manifest_is_refused(#[case] manifest: &str, #[case] said: &str) {
    let dir = tempfile::tempdir().expect("a directory");
    let src = dir.path().join("src");
    tree(&src, &format!("{MANIFEST}{manifest}\n"));
    let failure = Source::read(&src)
        .expect("a source")
        .build(dir.path(), false, 0)
        .expect_err("refused");
    assert!(failure.message.contains(said), "{}", failure.message);
}
