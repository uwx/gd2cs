//! GDScript 2 to C# (GodotSharp 4) converter.

pub mod diag;
pub mod emit;
pub mod project;
pub mod sema;
pub mod syntax;

use anyhow::Result;
use diag::{Diag, Diags};
use emit::csharp::{Emitter, collect_arities};
use sema::types::Ty;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub(crate) const RUNTIME: &str = include_str!("../runtime/Gd2CsRuntime.cs");

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub input: PathBuf,
    pub output: PathBuf,
    /// Discover types of unannotated declarations from the whole project.
    pub infer_types: bool,
    /// Replace collections that never reach the engine with C# types. Implies `infer_types`.
    pub lower: bool,
    pub rename_referenced: bool,
    pub force: bool,
    /// Write GDScript `int` as C# `int` instead of `long`.
    pub int32: bool,
}

#[derive(Debug)]
pub struct Report {
    pub diagnostics: Vec<Diag>,
}

impl Report {
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| d.severity == "error")
    }
}

/// Absolute form of a path that may not exist yet.
fn absolute(p: &Path) -> Result<PathBuf> {
    let mut head = std::path::absolute(p)?;
    let mut tail = Vec::new();
    while !head.exists() {
        let Some(name) = head.file_name() else { break };
        tail.push(name.to_owned());
        head.pop();
    }
    let mut out = head.canonicalize().unwrap_or(head);
    out.extend(tail.iter().rev());
    Ok(out)
}

fn check_output(opts: &Options) -> Result<()> {
    let out = absolute(&opts.output)?;
    let input = absolute(&opts.input)?;
    let root = if input.is_dir() { input.clone() } else { input.parent().map(Path::to_path_buf).unwrap_or_default() };
    let overlaps = if input.is_dir() { out.starts_with(&root) || root.starts_with(&out) } else { out == input };
    anyhow::ensure!(!overlaps, "the output must not contain or be inside the input");
    if !opts.force && out.exists() {
        anyhow::ensure!(out.is_dir() && out.read_dir()?.next().is_none(), "{} is not empty; use --force to overwrite", opts.output.display());
    }
    Ok(())
}

/// Converts a project or script. The input is never modified.
pub fn convert(opts: &Options) -> Result<Report> {
    check_output(opts)?;
    sema::types::set_int32(opts.int32);
    let infer = opts.infer_types || opts.lower;
    let mut diags = Diags::default();
    let mut project = project::load::load(&opts.input, infer, &mut diags)?;
    let paths = project.paths();
    let stems = project.stems();
    let project_ref = &mut project;
    let (asts, syms) = (&mut project_ref.asts, &mut project_ref.syms);
    // Reflective uses are only recognizable once receivers are typed.
    sema::infer::analyze(asts, syms, infer, &paths, &mut Diags::default());
    sema::infer::mark_reflective(asts, syms);
    sema::infer::analyze(asts, syms, infer, &paths, &mut diags);
    sema::infer::mark_ref_params(asts, syms, &paths, &mut diags);
    sema::naming::name_classes(asts, syms, &stems);
    sema::naming::name_members(syms, opts.rename_referenced, &paths, &mut diags);
    let records = if opts.lower { sema::escape::lower(asts, syms, &paths, &mut diags) } else { Vec::new() };

    let arities = collect_arities(asts);
    let mut generated = HashMap::new();
    let mut uses_runtime = false;
    let mut extra = Vec::new();
    for (i, file) in project.files.iter().enumerate() {
        let Some(class) = file.class else { continue };
        let emitter = Emitter {
            syms: &project.syms,
            asts: &project.asts,
            records: &records,
            arities: &arities,
            diags: &mut diags,
            path: &file.rel,
            class,
            out: String::new(),
            indent: 0,
            scopes: Vec::new(),
            taken: Default::default(),
            mutable: Default::default(),
            func: String::new(),
            ret: Ty::Void,
            in_static: false,
            accessor_of: None,
            uses_runtime: false,
            after: Vec::new(),
        };
        let (code, runtime) = emitter.file(class);
        uses_runtime |= runtime;
        generated.insert(i, code);
    }
    // Files that did not parse are copied by the project writer; a single file has no copy step.
    if project.single {
        for file in project.files.iter().filter(|f| f.class.is_none()) {
            extra.push((file.rel.clone(), file.src.clone()));
        }
    }
    if uses_runtime {
        extra.push(("Gd2CsRuntime.cs".into(), RUNTIME.to_string()));
    }
    if !project.syms.autoloads.is_empty() && generated.values().any(|c: &String| c.contains("Autoloads.")) {
        extra.push(("Autoloads.cs".into(), autoloads(&project, &records)));
    }
    if !records.is_empty() {
        extra.push(("Gd2CsTypes.cs".into(), record_types(&project, &records)));
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let uses_editor = generated.values().any(|code| code.split(|c| !is_word(c)).any(|w| sema::api::API.is_editor_type(w)));
    project::output::write_project(&project, &opts.output, uses_editor, &generated, &extra, &mut diags)?;
    diags.0.sort_by(|a, b| (&a.path, a.line, a.col).cmp(&(&b.path, b.line, b.col)));
    std::fs::create_dir_all(&opts.output)?;
    std::fs::write(opts.output.join("gd2cs-report.json"), serde_json::to_string_pretty(&diags.0)?)?;
    Ok(Report { diagnostics: diags.0 })
}

/// An emitter used only to spell types in the shared files.
fn namer<'a>(
    project: &'a project::load::Project,
    records: &'a [sema::escape::Record],
    arities: &'a emit::csharp::Arities,
    diags: &'a mut Diags,
) -> Emitter<'a> {
    Emitter {
        syms: &project.syms,
        asts: &project.asts,
        records,
        arities,
        diags,
        path: "",
        class: 0,
        out: String::new(),
        indent: 0,
        scopes: Vec::new(),
        taken: Default::default(),
        mutable: Default::default(),
        func: String::new(),
        ret: Ty::Void,
        in_static: false,
        accessor_of: None,
        uses_runtime: false,
        after: Vec::new(),
    }
}

fn autoloads(project: &project::load::Project, records: &[sema::escape::Record]) -> String {
    let (arities, mut diags) = (Default::default(), Diags::default());
    let names = namer(project, records, &arities, &mut diags);
    let mut out = String::from("using Godot;\n\ninternal static class Autoloads\n{\n");
    let mut all: Vec<_> = project.syms.autoloads.iter().collect();
    all.sort_by_key(|a| a.0);
    for (name, ty) in all {
        let tn = names.type_name(ty);
        let cs = sema::naming::escape(name);
        out.push_str(&format!(
            "    public static {tn} {cs} => ((SceneTree)Engine.GetMainLoop()).Root.GetNode<{tn}>({});\n",
            syntax::strings::encode(name)
        ));
    }
    out.push_str("}\n");
    out
}

fn record_types(project: &project::load::Project, records: &[sema::escape::Record]) -> String {
    let (arities, mut diags) = (Default::default(), Diags::default());
    let names = namer(project, records, &arities, &mut diags);
    let mut out = String::from("using Godot;\n");
    for r in records {
        let fields: Vec<(String, &String)> = r
            .fields
            .iter()
            .map(|f| {
                let nullable = f.optional && sema::escape::is_cs_struct(&f.ty, records);
                (names.type_name(&f.ty) + if nullable { "?" } else { "" }, &f.name)
            })
            .collect();
        if r.is_struct {
            let list: Vec<String> =
                fields.iter().zip(&r.fields).map(|((t, n), f)| if f.optional { format!("{t} {n} = null") } else { format!("{t} {n}") }).collect();
            out.push_str(&format!("\npublic readonly record struct {}({});\n", r.name, list.join(", ")));
        } else {
            out.push_str(&format!("\npublic sealed class {}\n{{\n", r.name));
            for (t, n) in fields {
                out.push_str(&format!("    public {t} {n};\n"));
            }
            out.push_str("}\n");
        }
    }
    out
}
