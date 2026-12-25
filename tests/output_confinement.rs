//! [MED-18] An output is written where its path says: never through a
//! symbolic link that leads out of the package, and never over the target of
//! a link that already holds the output's name.
use camino::{Utf8Path, Utf8PathBuf};

use cellscript::{compile, CompileOptions};
use std::path::Path;
use std::process::Command;

const MANIFEST: &str =
    "[package]\ncellscript_version = \">=0.40.0-alpha.1\"\nedition = \"2027\"\nname = \"demo\"\nversion = \"0.1.0\"\n";
const SOURCE: &str = "module demo::main;\n\npub action ping() -> u64 {\n    1\n}\n";

fn utf8(path: &Path) -> Utf8PathBuf {
    Utf8PathBuf::from_path_buf(path.to_path_buf()).expect("the temporary path is UTF-8")
}

#[cfg(unix)]
fn link(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn an_output_is_not_written_through_a_symlinked_directory_or_file() {
    let temp = tempfile::tempdir().unwrap();
    let package = utf8(&temp.path().join("package"));
    let outside = utf8(&temp.path().join("outside"));
    std::fs::create_dir_all(&package).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let result = compile("module output;\npub action run() -> u64 {\n    return 0;\n}\n", CompileOptions::default()).unwrap();

    // `build` is a directory of the package: the output lands in it.
    let output = package.join("build").join("main.s");
    result.write_to_path(&output).unwrap();
    assert!(output.is_file());

    // `build` links out of the package: nothing is written outside it.
    std::fs::remove_dir_all(package.join("build")).unwrap();
    link(outside.as_std_path(), package.join("build").as_std_path());
    let error = result.write_to_path(&output).unwrap_err().to_string();
    assert!(error.contains("reached through a symbolic link"), "{error}");
    assert!(!outside.join("main.s").exists());
    let nested = package.join("build/never-created/main.s");
    assert!(result.write_to_path(&nested).is_err());
    assert!(!outside.join("never-created").exists());

    // A directory deeper in the output path links out as well.
    std::fs::remove_file(package.join("build")).unwrap();
    std::fs::create_dir_all(package.join("build")).unwrap();
    link(outside.as_std_path(), package.join("build/asm").as_std_path());
    let deeper = package.join("build/asm/main.s");
    let error = result.write_to_path(&deeper).unwrap_err().to_string();
    assert!(error.contains("reached through a symbolic link"), "{error}");
    assert!(!outside.join("main.s").exists());

    // The output's own name is a link: its target keeps its bytes.
    std::fs::remove_file(package.join("build/asm")).unwrap();
    let kept = outside.join("kept.txt");
    std::fs::write(kept.as_std_path(), "keep me").unwrap();
    let linked = package.join("build/main.s");
    link(kept.as_std_path(), linked.as_std_path());
    let error = result.write_to_path(&linked).unwrap_err().to_string();
    assert!(error.contains("is a symbolic link"), "{error}");
    assert_eq!(std::fs::read_to_string(kept.as_std_path()).unwrap(), "keep me");

    // The sidecar files and the metadata answer the same way.
    std::fs::remove_file(package.join("build/main.s")).unwrap();
    std::fs::hard_link(&kept, &linked).unwrap();
    result.write_to_path(&linked).unwrap();
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "keep me");
    assert_eq!(std::fs::read(&linked).unwrap(), result.artifact_bytes);
    link(kept.as_std_path(), package.join("build/main.s.meta.json").as_std_path());
    let metadata = package.join("build/main.s.meta.json");
    let error = result.write_metadata_to_path(&metadata).unwrap_err().to_string();
    assert!(error.contains("is a symbolic link"), "{error}");
    assert_eq!(std::fs::read_to_string(kept.as_std_path()).unwrap(), "keep me");
}

/// A package the user did not write carries `build` as a link out of it.
#[cfg(unix)]
#[test]
fn cellc_build_and_doc_do_not_write_through_a_linked_output_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("demo_pkg");
    let outside = temp.path().join("outside");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(root.join("Cell.toml"), MANIFEST).unwrap();
    std::fs::write(root.join("src").join("main.cell"), SOURCE).unwrap();
    let cellc = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cellc"));
        command.current_dir(&root);
        command
    };

    link(&outside, &root.join("build"));
    let output = cellc().args(["build", "--json"]).output().unwrap();
    assert!(!output.status.success(), "a linked output directory must be refused");
    let report = format!("{}{}", String::from_utf8_lossy(&output.stderr), String::from_utf8_lossy(&output.stdout));
    assert!(report.contains("reached through a symbolic link"), "{report}");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing is written outside the package");

    std::fs::remove_file(root.join("build")).unwrap();
    link(&outside, &root.join("docs"));
    let output = cellc().args(["doc", "--format", "markdown", "--json"]).output().unwrap();
    assert!(!output.status.success(), "a linked docs directory must be refused");
    let report = format!("{}{}", String::from_utf8_lossy(&output.stderr), String::from_utf8_lossy(&output.stdout));
    assert!(report.contains("reached through a symbolic link"), "{report}");
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing is written outside the package");

    // With directories of its own the package builds and documents as before.
    std::fs::remove_file(root.join("docs")).unwrap();
    let output = cellc().args(["build", "--json"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(root.join("build").join("main.s").exists());
    let output = cellc().args(["doc", "--format", "markdown", "--json"]).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(root.join("docs").join("cellscript-api.md").exists());
}

/// A path stated with `.` and `..` is the directory it names once read
/// lexically; a link is not.
#[test]
fn an_output_directory_is_compared_with_its_lexically_stated_path() {
    let temp = tempfile::tempdir().unwrap();
    let package = utf8(&temp.path().join("package"));
    std::fs::create_dir_all(package.join("build")).unwrap();
    let result = compile("module output;\npub action run() -> u64 {\n    return 0;\n}\n", CompileOptions::default()).unwrap();
    let dotted = format!("{}/build/./nested/../main.s", package);
    result.write_to_path(Utf8Path::new(&dotted)).unwrap();
    assert!(package.join("build/main.s").is_file());
}
