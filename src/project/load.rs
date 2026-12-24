//! Reads a project and links its scenes to script classes.

use super::scene::{self, Section, ext_id};
use crate::diag::Diags;
use crate::sema::api::API;
use crate::sema::symbols::{ClassSym, Sym, SymKind, Symbols};
use crate::sema::types::Ty;
use crate::syntax::ast::*;
use crate::syntax::lower;
use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub struct SrcFile {
    /// Path relative to the project root, with `/`.
    pub rel: String,
    pub src: String,
    /// Outer class, unless the file did not parse.
    pub class: Option<usize>,
    pub uid: Option<String>,
}

/// A name written in a scene or resource that has to follow a rename.
pub struct SceneRef {
    pub file: String,
    pub line: usize,
    /// `method`, `signal` or `key`.
    pub what: &'static str,
    pub class: usize,
    pub name: String,
}

#[derive(Default)]
pub struct Project {
    pub root: PathBuf,
    /// A single `.gd` file rather than a directory with `project.godot`.
    pub single: bool,
    pub files: Vec<SrcFile>,
    pub asts: Vec<Class>,
    pub syms: Symbols,
    pub refs: Vec<SceneRef>,
    /// The binary scenes and resources that use scripts.
    pub binaries: HashMap<String, super::binary::Binary>,
}

impl Project {
    pub fn paths(&self) -> Vec<String> {
        self.files.iter().map(|f| f.rel.clone()).collect()
    }

    /// (file stem, parent directory) per file, for class names.
    pub fn stems(&self) -> Vec<(String, String)> {
        self.files
            .iter()
            .map(|f| {
                let p = Path::new(&f.rel);
                let text = |s: Option<&std::ffi::OsStr>| s.and_then(|s| s.to_str()).unwrap_or("").to_string();
                (text(p.file_stem()), text(p.parent().and_then(Path::file_name)))
            })
            .collect()
    }
}

/// Files of the project, relative and sorted; `.godot` and `.gdignore`d folders are skipped.
pub fn walk(root: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let walker = walkdir::WalkDir::new(root).sort_by_file_name().into_iter().filter_entry(|e| {
        e.depth() == 0 || !e.file_type().is_dir() || (e.file_name() != ".godot" && e.file_name() != ".git" && !e.path().join(".gdignore").exists())
    });
    for entry in walker {
        let entry = entry?;
        if entry.file_type().is_file() {
            let rel = entry.path().strip_prefix(root).expect("walked from root");
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(out)
}

pub fn load(input: &Path, infer: bool, diags: &mut Diags) -> Result<Project> {
    let mut p = Project::default();
    let (scripts, others) = if input.is_dir() {
        anyhow::ensure!(input.join("project.godot").is_file(), "{} has no project.godot", input.display());
        p.root = input.to_path_buf();
        walk(input)?.into_iter().partition::<Vec<_>, _>(|f| f.ends_with(".gd"))
    } else {
        anyhow::ensure!(input.extension().is_some_and(|e| e == "gd"), "{} is neither a project nor a .gd file", input.display());
        p.root = input.parent().map(Path::to_path_buf).unwrap_or_default();
        p.single = true;
        let name = input.file_name().context("no file name")?.to_string_lossy().into_owned();
        (vec![name], Vec::new())
    };
    let mut unparsed_words = HashSet::new();
    for rel in scripts {
        let path = p.root.join(&rel);
        let src = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let src = src.strip_prefix('\u{feff}').map(str::to_string).unwrap_or(src);
        let uid = std::fs::read_to_string(p.root.join(format!("{rel}.uid"))).ok().map(|s| s.trim().to_string());
        let parsed = lower::parse(&src);
        let class = match parsed.error {
            Some(pos) => {
                diags.error(&rel, pos, "GD2CS001", "parse error; the file is copied unchanged".into());
                unparsed_words.extend(src.split(|c: char| !c.is_alphanumeric() && c != '_').map(str::to_string));
                None
            }
            None => {
                let file = p.files.len();
                let id = add_class(&mut p, parsed.class, file, None);
                p.syms.paths.insert(format!("res://{rel}"), id);
                if let Some(n) = &p.asts[id].name {
                    p.syms.globals.insert(n.clone(), id);
                }
                Some(id)
            }
        };
        p.files.push(SrcFile { rel, src, class, uid });
    }
    resolve_bases(&mut p, diags);
    crate::sema::infer::declare(&p.asts, &mut p.syms);
    preload_consts(&mut p);
    let scenes = read_scenes(&p.root, &others)?;
    autoloads(&mut p, &scenes)?;
    crate::sema::infer::declare_types(&p.asts, &mut p.syms, infer);
    link_scenes(&mut p, &scenes);
    link_binaries(&mut p, &others, diags)?;
    for c in &mut p.syms.classes {
        for m in &mut c.members {
            if unparsed_words.contains(&m.name) || (p.single && !m.name.starts_with('_')) {
                m.external = true;
                m.pinned = true;
            }
        }
    }
    Ok(p)
}

fn add_class(p: &mut Project, mut class: Class, file: usize, outer: Option<usize>) -> usize {
    let id = p.asts.len();
    class.id = id;
    p.asts.push(Class::default());
    p.syms.classes.push(ClassSym { file, outer, gd_name: class.name.clone(), ..ClassSym::default() });
    for m in &mut class.members {
        if let MemberKind::Class(inner) = &mut m.kind {
            let name = inner.name.clone().unwrap_or_default();
            let child = add_class(p, std::mem::take(inner), file, Some(id));
            inner.id = child;
            inner.name = Some(name.clone());
            p.syms.classes[id].inner.insert(name, child);
        }
    }
    p.asts[id] = class;
    id
}

fn resolve_bases(p: &mut Project, diags: &mut Diags) {
    for c in &mut p.syms.classes {
        c.base = Ty::Engine("RefCounted".into());
    }
    for i in 0..p.asts.len() {
        let Some(name) = p.asts[i].extends.clone() else { continue };
        let base = if name.starts_with("res://") {
            p.syms.paths.get(&name).map(|c| Ty::Script(*c))
        } else {
            p.syms.named_type(i, &name)
        };
        match base {
            Some(t) if t.is_object() => p.syms.classes[i].base = t,
            _ => {
                let file = p.syms.classes[i].file;
                diags.error(&p.files[file].rel, p.asts[i].pos, "GD2CS003", format!("unknown base class `{name}`"));
            }
        }
    }
}

/// `const X = preload("res://x.gd")` names a type usable in annotations.
fn preload_consts(p: &mut Project) {
    for (i, ast) in p.asts.iter().enumerate() {
        for m in &ast.members {
            let MemberKind::Const(l, value) = &m.kind else { continue };
            let ExprKind::Call(f, args) = &value.kind else { continue };
            let (ExprKind::Ident(f), [Expr { kind: ExprKind::Str(path), .. }]) = (&f.kind, args.as_slice()) else { continue };
            if (f == "preload" || f == "load")
                && let Some(c) = p.syms.paths.get(path)
                && let Some(s) = p.syms.classes[i].get_mut(&l.name)
            {
                s.ty = Ty::Meta(Box::new(Ty::Script(*c)));
                s.declared = true;
            }
        }
    }
}

struct SceneFile {
    rel: String,
    sections: Vec<Section>,
    /// ext_resource id -> `res://` path.
    ext: HashMap<String, String>,
}

struct Node<'a> {
    section: &'a Section,
    /// Relative to the scene root, `""` for the root itself.
    path: String,
}

impl SceneFile {
    fn nodes(&self) -> impl Iterator<Item = Node<'_>> {
        self.sections.iter().filter(|s| s.kind == "node").map(|section| {
            let name = section.attr("name").unwrap_or("");
            let path = match section.attr("parent") {
                None => String::new(),
                Some(".") => name.to_string(),
                Some(parent) => format!("{parent}/{name}"),
            };
            Node { section, path }
        })
    }

    fn resource<'a>(&'a self, value: Option<&str>) -> Option<&'a str> {
        self.ext.get(ext_id(value?)?).map(String::as_str)
    }
}

fn read_scenes(root: &Path, files: &[String]) -> Result<HashMap<String, SceneFile>> {
    let mut out = HashMap::new();
    for rel in files.iter().filter(|f| f.ends_with(".tscn") || f.ends_with(".tres")) {
        let bytes = std::fs::read(root.join(rel)).with_context(|| format!("reading {rel}"))?;
        let sections = scene::parse(&String::from_utf8_lossy(&bytes));
        let ext = sections
            .iter()
            .filter(|s| s.kind == "ext_resource")
            .filter_map(|s| Some((s.attr("id")?.to_string(), s.attr("path")?.to_string())))
            .collect();
        out.insert(format!("res://{rel}"), SceneFile { rel: rel.clone(), sections, ext });
    }
    Ok(out)
}

/// The script class and type of the node at `path` in `scene`.
fn node_info(p: &Project, scenes: &HashMap<String, SceneFile>, scene: &str, path: &str, depth: u32) -> Option<(Option<usize>, Ty)> {
    let file = scenes.get(scene)?;
    if depth > 16 {
        return None;
    }
    let direct = file.nodes().find(|n| n.path == path);
    if let Some(n) = &direct {
        let own = file.resource(n.section.prop("script")).and_then(|r| p.syms.paths.get(r)).copied();
        let base = match file.resource(n.section.attr_raw("instance")) {
            Some(sub) => node_info(p, scenes, sub, "", depth + 1),
            None => n.section.attr("type").and_then(|t| API.engine_class(t)).map(|t| (None, Ty::Engine(t.to_string()))),
        };
        if let Some(c) = own {
            return Some((Some(c), Ty::Script(c)));
        }
        if base.is_some() {
            return base;
        }
    }
    // Inside an instanced child scene.
    for n in file.nodes() {
        let rest = if n.path.is_empty() { Some(path) } else { path.strip_prefix(&n.path).and_then(|r| r.strip_prefix('/')) };
        if let Some(rest) = rest.filter(|r| !r.is_empty())
            && let Some(sub) = file.resource(n.section.attr_raw("instance"))
            && let Some(found) = node_info(p, scenes, sub, rest, depth + 1)
        {
            return Some(found);
        }
    }
    direct.map(|_| (None, Ty::Engine("Node".into())))
}

fn join_path(from: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = from.split('/').filter(|s| !s.is_empty()).collect();
    for seg in rel.split('/') {
        match seg {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn autoloads(p: &mut Project, scenes: &HashMap<String, SceneFile>) -> Result<()> {
    if p.single {
        return Ok(());
    }
    let text = std::fs::read_to_string(p.root.join("project.godot")).context("reading project.godot")?;
    for s in scene::parse(&text).iter().filter(|s| s.kind == "autoload") {
        for (_, name, value) in &s.props {
            let path = scene::unquote(value).trim_start_matches('*');
            let ty = match p.syms.paths.get(path) {
                Some(c) => Ty::Script(*c),
                None => node_info(p, scenes, path, "", 0).map(|i| i.1).unwrap_or(Ty::Engine("Node".into())),
            };
            p.syms.autoloads.insert(name.clone(), ty);
        }
    }
    Ok(())
}

fn mark(syms: &mut Symbols, class: usize, name: &str, f: impl FnOnce(&mut Sym)) -> Option<usize> {
    let owner = syms.find(class, name)?.0;
    f(syms.classes[owner].get_mut(name)?);
    Some(owner)
}

fn link_scenes(p: &mut Project, scenes: &HashMap<String, SceneFile>) {
    // `$path` expressions per script class.
    let mut wanted: Vec<HashSet<String>> = vec![HashSet::new(); p.asts.len()];
    for (i, ast) in p.asts.iter().enumerate() {
        crate::sema::naming::visit_exprs(ast, &mut |e| {
            if let ExprKind::GetNode(path) = &e.kind {
                wanted[i].insert(path.clone());
            }
        });
    }
    let mut node_types: HashMap<(usize, String), Ty> = HashMap::new();
    let mut pinned: HashSet<String> = HashSet::new();
    let mut names: Vec<&String> = scenes.keys().collect();
    names.sort();
    for key in names {
        let file = &scenes[key];
        for node in file.nodes() {
            let Some((Some(class), _)) = node_info(p, scenes, key, &node.path, 0) else { continue };
            for (line, prop, _) in &node.section.props {
                if let Some(owner) = mark(&mut p.syms, class, prop, |s| s.external = true) {
                    p.refs.push(SceneRef { file: file.rel.clone(), line: *line, what: "key", class: owner, name: prop.clone() });
                }
            }
            let mut cur = Some(class);
            while let Some(c) = cur {
                for path in &wanted[c] {
                    let found = match path.strip_prefix('%') {
                        Some(unique) => {
                            let (head, tail) = unique.split_once('/').unwrap_or((unique, ""));
                            file.nodes()
                                .find(|n| n.section.attr("name") == Some(head) && n.section.prop("unique_name_in_owner") == Some("true"))
                                .and_then(|n| node_info(p, scenes, key, &join_path(&n.path, tail), 0))
                        }
                        None if path.starts_with('/') => None,
                        None => node_info(p, scenes, key, &join_path(&node.path, path), 0),
                    };
                    if let Some((_, ty)) = found {
                        node_types.entry((c, path.clone())).and_modify(|t| *t = p.syms.common_base(t, &ty)).or_insert(ty);
                    }
                }
                cur = p.syms.script_base(c);
            }
        }
        for s in &file.sections {
            if matches!(s.kind.as_str(), "resource" | "sub_resource")
                && let Some(class) = file.resource(s.prop("script")).and_then(|r| p.syms.paths.get(r)).copied()
            {
                for (line, prop, _) in &s.props {
                    if let Some(owner) = mark(&mut p.syms, class, prop, |m| m.external = true) {
                        p.refs.push(SceneRef { file: file.rel.clone(), line: *line, what: "key", class: owner, name: prop.clone() });
                    }
                }
            }
            if s.kind == "sub_resource" || s.kind == "resource" {
                for (_, key, value) in &s.props {
                    if !key.starts_with("tracks/") {
                        continue;
                    }
                    if key.ends_with("/path")
                        && let Some((_, prop)) = value.trim_end_matches("\")").split_once(':')
                    {
                        pinned.insert(prop.split(':').next().unwrap_or(prop).to_string());
                    }
                    if key.ends_with("/keys") {
                        for part in value.split("\"method\": &\"").skip(1) {
                            pinned.insert(part.split('"').next().unwrap_or("").to_string());
                        }
                    }
                }
            }
            if s.kind == "connection" {
                connection(p, scenes, key, s);
            }
        }
    }
    p.syms.node_types = node_types;
    for c in &mut p.syms.classes {
        for m in &mut c.members {
            if pinned.contains(&m.name) {
                m.external = true;
                m.pinned = true;
            }
        }
    }
}

/// Keeps the names that binary scenes and resources use.
fn link_binaries(p: &mut Project, files: &[String], diags: &mut Diags) -> Result<()> {
    for rel in files.iter().filter(|f| f.ends_with(".scn") || f.ends_with(".res")) {
        let bytes = std::fs::read(p.root.join(rel)).with_context(|| format!("reading {rel}"))?;
        let Some(data) = super::binary::Binary::read(&bytes) else {
            diags.warn(rel, Pos { line: 1, col: 1 }, "GD2CS006", "cannot read this file; the scripts and members it uses may have been renamed".into());
            continue;
        };
        let names = data.names();
        if names.paths.iter().any(|n| p.syms.paths.contains_key(n)) {
            p.binaries.insert(rel.clone(), data);
        }
        for path in names.paths {
            let Some(mut class) = p.syms.paths.get(&path).copied() else { continue };
            for _ in 0..=p.syms.classes.len() {
                for m in p.syms.classes[class].members.iter_mut().filter(|m| names.identifiers.contains(&m.name)) {
                    m.external = true;
                    m.pinned = true;
                }
                match p.syms.script_base(class) {
                    Some(b) => class = b,
                    None => break,
                }
            }
        }
    }
    Ok(())
}

fn connection(p: &mut Project, scenes: &HashMap<String, SceneFile>, key: &str, s: &Section) {
    let (Some(signal), Some(from), Some(to), Some(method)) = (s.attr("signal"), s.attr("from"), s.attr("to"), s.attr("method")) else {
        return;
    };
    let strip = |n: &str| if n == "." { String::new() } else { n.to_string() };
    let from = node_info(p, scenes, key, &strip(from), 0);
    let to = node_info(p, scenes, key, &strip(to), 0).and_then(|i| i.0);
    let file = scenes[key].rel.clone();
    let mut handler = None;
    if let Some(to) = to
        && let Some(owner) = mark(&mut p.syms, to, method, |m| {
            m.external = true;
            m.engine_called = true;
            m.signal_handler = true;
        })
    {
        p.refs.push(SceneRef { file: file.clone(), line: s.line, what: "method", class: owner, name: method.to_string() });
        handler = Some(owner);
    }
    let Some((script, ty)) = from else { return };
    if let Some(c) = script
        && let Some(owner) = mark(&mut p.syms, c, signal, |m| m.external = true)
    {
        p.refs.push(SceneRef { file, line: s.line, what: "signal", class: owner, name: signal.to_string() });
        if let Some(h) = handler {
            p.syms.connections.push(((owner, signal.to_string()), (h, method.to_string())));
        }
        return;
    }
    let engine = match &ty {
        Ty::Script(c) => p.syms.engine_base(*c).to_string(),
        Ty::Engine(e) => e.clone(),
        _ => return,
    };
    let Some(h) = handler else { return };
    let Some((_, sig)) = API.member(&engine, signal, &["signal"]) else { return };
    let Some(m) = p.syms.classes[h].get_mut(method).filter(|m| m.kind == SymKind::Func) else { return };
    for (param, cs) in m.params.iter_mut().zip(&sig.params) {
        if !param.declared {
            param.ty = API.cs_ty(&cs.ty);
            param.declared = true;
        }
    }
}
