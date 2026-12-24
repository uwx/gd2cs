//! Writes the converted project.

use super::load::{Project, walk};
use crate::diag::Diags;
use crate::sema::symbols::Symbols;
use crate::syntax::ast::Pos;
use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::Path;

fn write(path: &Path, content: impl AsRef<[u8]>) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::write(path, content).with_context(|| format!("writing {}", path.display()))
}

/// `a/player.gd` -> `a/Player.cs`
pub fn cs_path(rel: &str, class: &str) -> String {
    match rel.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{class}.cs"),
        None => format!("{class}.cs"),
    }
}

/// Applies the renames of scene references to one scene or resource.
fn rename_refs(project: &Project, syms: &Symbols, rel: &str, text: &str) -> String {
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    for r in project.refs.iter().filter(|r| r.file == rel) {
        let Some(sym) = syms.classes[r.class].get(&r.name) else { continue };
        if sym.cs == r.name {
            continue;
        }
        let Some(line) = lines.get_mut(r.line) else { continue };
        match r.what {
            "key" => {
                if let Some(rest) = line.strip_prefix(&r.name) {
                    *line = format!("{}{rest}", sym.cs);
                }
            }
            what => *line = line.replace(&format!(" {what}=\"{}\"", r.name), &format!(" {what}=\"{}\"", sym.cs)),
        }
    }
    lines.join("\n")
}

/// Sets `key=value` in `[section]`, adding either when missing.
fn set_setting(text: &mut String, section: &str, key: &str, value: &str) {
    let header = format!("[{section}]");
    let Some(start) = text.find(&header) else {
        text.push_str(&format!("\n{header}\n\n{key}={value}\n"));
        return;
    };
    let body = start + header.len();
    let end = text[body..].find("\n[").map(|i| body + i).unwrap_or(text.len());
    if !text[body..end].contains(&format!("\n{key}=")) {
        text.insert_str(body, &format!("\n\n{key}={value}"));
    }
}

fn project_settings(mut text: String, assembly: &str) -> String {
    set_setting(&mut text, "dotnet", "project/assembly_name", &format!("\"{assembly}\""));
    if let Some(start) = text.find("config/features=PackedStringArray(") {
        let end = text[start..].find(')').map(|i| start + i);
        if let Some(end) = end
            && !text[start..end].contains("\"C#\"")
        {
            text.insert_str(end, ", \"C#\"");
        }
    }
    text
}

fn assembly_name(settings: &str) -> String {
    let find = |key: &str| {
        settings.lines().find_map(|l| l.strip_prefix(key)).map(|v| v.trim().trim_matches('"').to_string()).filter(|v| !v.is_empty())
    };
    let name = find("project/assembly_name=").or_else(|| find("config/name=")).unwrap_or_else(|| "Project".into());
    name.chars().map(|c| if c.is_alphanumeric() || c == '.' || c == '_' || c == ' ' || c == '-' { c } else { '_' }).collect()
}

fn solution(name: &str) -> String {
    let guid = "{9E0A1C7B-3B1A-4A55-9A61-6D2C0F2B7A11}";
    let mut s = format!(
        "Microsoft Visual Studio Solution File, Format Version 12.00\n# Visual Studio 2012\nProject(\"{{FAE04EC0-301F-11D3-BF4B-00C04F79EFBC}}\") = \"{name}\", \"{name}.csproj\", \"{guid}\"\nEndProject\nGlobal\n\tGlobalSection(SolutionConfigurationPlatforms) = preSolution\n"
    );
    let configs = ["Debug", "ExportDebug", "ExportRelease"];
    for c in configs {
        s.push_str(&format!("\t\t{c}|Any CPU = {c}|Any CPU\n"));
    }
    s.push_str("\tEndGlobalSection\n\tGlobalSection(ProjectConfigurationPlatforms) = postSolution\n");
    for c in configs {
        s.push_str(&format!("\t\t{guid}.{c}|Any CPU.ActiveCfg = {c}|Any CPU\n\t\t{guid}.{c}|Any CPU.Build.0 = {c}|Any CPU\n"));
    }
    s.push_str("\tEndGlobalSection\nEndGlobal\n");
    s
}

const CSPROJ: &str = r#"<Project Sdk="Godot.NET.Sdk/4.7.2">
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
    <EnableDynamicLoading>true</EnableDynamicLoading>
    <Nullable>disable</Nullable>
  </PropertyGroup>
</Project>
"#;

/// For projects that use editor classes. Godot leaves them out of exports, where GDScript only
/// fails when such code runs; referencing them gives C# the same behaviour.
const EDITOR_API: &str = r#"  <ItemGroup Condition="'$(Configuration)' != 'Debug'">
    <PackageReference Include="GodotSharpEditor" Version="4.7.2" />
  </ItemGroup>
</Project>
"#;

/// `generated` maps source file index to its C#; `extra` are additional (path, content) files.
pub fn write_project(project: &Project, out: &Path, uses_editor: bool, generated: &HashMap<usize, String>, extra: &[(String, String)], diags: &mut Diags) -> Result<()> {
    let syms = &project.syms;
    // `res://old.gd` -> `res://New.cs`
    let mut moves: Vec<(String, String)> = Vec::new();
    for (i, file) in project.files.iter().enumerate() {
        let (Some(class), Some(code)) = (file.class, generated.get(&i)) else { continue };
        let target = cs_path(&file.rel, &syms.classes[class].cs);
        write(&out.join(&target), code)?;
        if let Some(uid) = &file.uid {
            write(&out.join(format!("{target}.uid")), format!("{uid}\n"))?;
        }
        moves.push((format!("res://{}", file.rel), format!("res://{target}")));
    }
    for (rel, content) in extra {
        write(&out.join(rel), content)?;
    }
    if project.single {
        return Ok(());
    }
    // Longest first, so that no path rewrites part of another.
    moves.sort_by_key(|m| std::cmp::Reverse(m.0.len()));
    let converted: HashSet<&str> = project.files.iter().enumerate().filter(|(i, _)| generated.contains_key(i)).map(|(_, f)| f.rel.as_str()).collect();
    let mut has_csproj = false;
    let mut assembly = String::new();
    for rel in walk(&project.root)? {
        has_csproj |= rel.ends_with(".csproj") && !rel.contains('/');
        if converted.contains(rel.as_str()) || rel.strip_suffix(".uid").is_some_and(|r| converted.contains(r)) {
            continue;
        }
        let from = project.root.join(&rel);
        let to = out.join(&rel);
        if let Some(data) = project.binaries.get(&rel) {
            let (data, failed) = data.with_paths(&moves);
            for (old, new) in failed {
                let message = format!("cannot replace `{old}` with the longer `{new}`; save this file as text first");
                diags.error(&rel, Pos { line: 1, col: 1 }, "GD2CS002", message);
            }
            write(&to, data)?;
            continue;
        }
        let text_like = [".tscn", ".tres", ".godot", ".cfg"].iter().any(|e| rel.ends_with(e));
        if !text_like {
            if let Some(dir) = to.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::copy(&from, &to).with_context(|| format!("copying {rel}"))?;
            continue;
        }
        let bytes = std::fs::read(&from).with_context(|| format!("reading {rel}"))?;
        let Ok(mut text) = String::from_utf8(bytes) else {
            std::fs::copy(&from, &to)?;
            continue;
        };
        text = rename_refs(project, syms, &rel, &text);
        for (old, new) in &moves {
            text = text.replace(&format!("\"{old}\""), &format!("\"{new}\"")).replace(&format!("\"*{old}\""), &format!("\"*{new}\""));
        }
        if rel.ends_with("plugin.cfg") {
            // The entry point is relative to the file.
            let dir = rel.rsplit_once('/').map(|d| format!("res://{}/", d.0)).unwrap_or_else(|| "res://".into());
            for (old, new) in &moves {
                if let (Some(old), Some(new)) = (old.strip_prefix(&dir), new.strip_prefix(&dir)) {
                    text = text.replace(&format!("\"{old}\""), &format!("\"{new}\""));
                }
            }
        }
        if rel == "project.godot" {
            assembly = assembly_name(&text);
            text = project_settings(text, &assembly);
        }
        write(&to, text)?;
    }
    if !has_csproj {
        let csproj = if uses_editor { CSPROJ.replace("</Project>\n", EDITOR_API) } else { CSPROJ.to_string() };
        write(&out.join(format!("{assembly}.csproj")), csproj)?;
        write(&out.join(format!("{assembly}.sln")), solution(&assembly))?;
    }
    Ok(())
}
