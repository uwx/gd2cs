use crate::syntax::ast::Pos;
use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Diag {
    pub path: String,
    pub line: u32,
    pub col: u32,
    pub severity: &'static str,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct Diags(pub Vec<Diag>);

impl Diags {
    fn push(&mut self, path: &str, pos: Pos, severity: &'static str, code: &str, message: String) {
        let d = Diag { path: path.to_string(), line: pos.line, col: pos.col, severity, code: code.to_string(), message };
        if !self.0.contains(&d) {
            self.0.push(d);
        }
    }

    pub fn error(&mut self, path: &str, pos: Pos, code: &str, message: String) {
        self.push(path, pos, "error", code, message);
    }

    pub fn warn(&mut self, path: &str, pos: Pos, code: &str, message: String) {
        self.push(path, pos, "warning", code, message);
    }

    pub fn has_errors(&self) -> bool {
        self.0.iter().any(|d| d.severity == "error")
    }
}
