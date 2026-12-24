//! Converts every `tests/fixtures/<case>/in.gd` and compares with `expected.cs`.
//! A first line `# options: ...` names fields of `Options` to turn on. `GD2CS_BLESS=1` rewrites the expectations.

use gd2cs::{Options, convert};
use std::path::Path;

/// Generated files, diagnostics first.
fn render(case: &Path) -> String {
    let source = std::fs::read_to_string(case.join("in.gd")).unwrap();
    let options = source.lines().next().and_then(|l| l.strip_prefix("# options:")).unwrap_or("");
    let name = case.file_name().unwrap().to_str().unwrap();
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("golden").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    let (input, output) = (dir.join("in"), dir.join("out"));
    std::fs::create_dir_all(&input).unwrap();
    std::fs::write(input.join("project.godot"), "config_version=5\n").unwrap();
    std::fs::write(input.join("in.gd"), &source).unwrap();
    let report = convert(&Options {
        input,
        output: output.clone(),
        infer_types: options.contains("infer_types"),
        lower: options.contains("lower"),
        int32: options.contains("int32"),
        ..Options::default()
    })
    .unwrap();
    let mut out = String::new();
    for d in report.diagnostics {
        out.push_str(&format!("// {}:{} {} {}: {}\n", d.line, d.col, d.severity, d.code, d.message));
    }
    for file in ["In.cs", "Annotated.cs", "Gd2CsTypes.cs"] {
        if let Ok(code) = std::fs::read_to_string(output.join(file)) {
            out.push_str(&code);
        }
    }
    out
}

#[test]
fn golden() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let bless = std::env::var_os("GD2CS_BLESS").is_some();
    let mut failed = Vec::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let case = entry.unwrap().path();
        if !case.join("in.gd").is_file() {
            continue;
        }
        let actual = render(&case);
        assert!(!actual.contains("__TYPE__"), "{}", case.display());
        let expected = case.join("expected.cs");
        if bless {
            std::fs::write(&expected, &actual).unwrap();
        } else if std::fs::read_to_string(&expected).unwrap_or_default().replace("\r\n", "\n") != actual {
            eprintln!("--- {}\n{actual}", case.display());
            failed.push(case);
        }
    }
    assert!(failed.is_empty(), "changed output: {failed:?}");
}
