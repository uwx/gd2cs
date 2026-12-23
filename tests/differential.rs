//! Runs each project under `tests/fixtures/run` in Godot before and after conversion.
//! Needs `GODOT` (path of the .NET editor's console executable) and `dotnet`.

use gd2cs::{Options, convert};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The `@@ ` lines a project prints.
fn run(godot: &Path, project: &Path) -> Vec<String> {
    let out = Command::new(godot).args(["--headless", "--quit-after", "600", "--path"]).arg(project).output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let errors: Vec<&str> = text.lines().filter(|l| l.contains("SCRIPT ERROR") || l.contains("ERROR:")).collect();
    assert!(errors.is_empty(), "{}: {errors:#?}", project.display());
    text.lines().filter(|l| l.starts_with("@@ ")).map(str::to_string).collect()
}

#[test]
fn converted_projects_behave_like_the_originals() {
    let Some(godot) = std::env::var_os("GODOT").map(PathBuf::from) else {
        eprintln!("skipped: GODOT is not set");
        return;
    };
    let packages = godot.parent().unwrap().join("GodotSharp/Tools/nupkgs");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/run");
    for entry in std::fs::read_dir(fixtures).unwrap() {
        let source = entry.unwrap().path();
        if !source.join("main.gd").is_file() {
            continue;
        }
        let expected = run(&godot, &source);
        assert!(!expected.is_empty(), "{} prints nothing", source.display());
        for (tag, infer_types, lower, rename_referenced, int32) in [
            ("plain", false, false, false, false),
            ("infer", true, false, false, false),
            ("lower", false, true, false, false),
            ("rename", false, true, true, false),
            ("int32", true, false, false, true),
        ] {
            // `int64` needs values that C# `int` cannot hold.
            if int32 && source.ends_with("int64") {
                continue;
            }
            let name = format!("{}-{tag}", source.file_name().unwrap().to_string_lossy());
            let output = Path::new(env!("CARGO_TARGET_TMPDIR")).join("differential").join(name);
            let _ = std::fs::remove_dir_all(&output);
            let report =
                convert(&Options { input: source.clone(), output: output.clone(), infer_types, lower, rename_referenced,  int32, force: false }).unwrap();
            assert!(!report.has_errors(), "{:#?}", report.diagnostics);
            std::fs::write(
                output.join("nuget.config"),
                format!("<configuration><packageSources><add key=\"godot\" value=\"{}\" /></packageSources></configuration>", packages.display()),
            )
            .unwrap();
            let build = Command::new("dotnet").args(["build", "-nologo"]).current_dir(&output).output().unwrap();
            assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stdout));
            assert_eq!(run(&godot, &output), expected, "{}", output.display());
        }
    }
}
