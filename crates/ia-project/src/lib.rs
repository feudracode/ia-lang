//! Multi-file module resolution (`use`) and project manifest (`ia.toml`) loader.
//!
//! Filesystem I/O lives in this crate (outside the 8 OS-free compiler crates so
//! the browser WASM Playground remains 100% OS-independent).

use ia_ast::*;
use ia_diagnostics::{closest_matches, Diagnostic, DiagnosticCategory};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IaManifest {
    pub name: String,
    pub version: String,
    pub entry: PathBuf,
    pub dependencies: HashMap<String, PathBuf>,
}

pub struct LoadedProject {
    pub entry_file: String,
    pub entry_source: String,
    pub sources: HashMap<String, String>,
    pub program: Program,
    pub diagnostics: Vec<Diagnostic>,
    pub manifest: Option<IaManifest>,
}

/// Parse a minimal `ia.toml` project manifest (`[package]` and `[dependencies]`).
pub fn parse_manifest(text: &str, root_dir: &Path) -> Result<IaManifest, String> {
    let mut name = root_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("ia_app")
        .to_string();
    let mut version = "0.1.0".to_string();
    let mut entry = PathBuf::from("src/main.ia");
    let mut dependencies = HashMap::new();
    let mut section = String::new();

    for (idx, raw_line) in text.lines().enumerate() {
        let line = strip_toml_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("ia.toml:{}: expected `key = value`", idx + 1));
        };
        let key = k.trim();
        let val = v.trim();
        match section.as_str() {
            "package" => match key {
                "name" => name = unquote_toml(val)?,
                "version" => version = unquote_toml(val)?,
                "entry" => entry = PathBuf::from(unquote_toml(val)?),
                _ => {}
            },
            "dependencies" => {
                let dep_path = if val.starts_with('{') && val.ends_with('}') {
                    let inner = &val[1..val.len() - 1];
                    let mut found = None;
                    for pair in inner.split(',') {
                        if let Some((dk, dv)) = pair.split_once('=')
                            && dk.trim() == "path"
                        {
                            found = Some(unquote_toml(dv.trim())?);
                        }
                    }
                    found.ok_or_else(|| {
                        format!("ia.toml:{}: dependency `{key}` missing `path = \"...\"`", idx + 1)
                    })?
                } else {
                    unquote_toml(val)?
                };
                dependencies.insert(key.to_string(), root_dir.join(dep_path));
            }
            _ => {}
        }
    }

    Ok(IaManifest {
        name,
        version,
        entry,
        dependencies,
    })
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_str = false;
    let mut escape = false;
    for (i, ch) in line.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        match ch {
            '\\' if in_str => escape = true,
            '"' => in_str = !in_str,
            '#' if !in_str => return &line[..i],
            _ => {}
        }
    }
    line
}

fn unquote_toml(s: &str) -> Result<String, String> {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        Ok(t[1..t.len() - 1].to_string())
    } else {
        Err(format!("expected quoted string in ia.toml, found `{t}`"))
    }
}

/// Find the nearest `ia.toml` for a file, directory, or manifest path.
pub fn find_manifest(start: &Path) -> Option<(PathBuf, IaManifest)> {
    if start.is_dir() {
        let m = start.join("ia.toml");
        if m.is_file() {
            let text = fs::read_to_string(&m).ok()?;
            let manifest = parse_manifest(&text, start).ok()?;
            return Some((start.to_path_buf(), manifest));
        }
        return None;
    }
    if start.file_name().and_then(|s| s.to_str()) == Some("ia.toml") && start.is_file() {
        let root = start.parent().unwrap_or_else(|| Path::new("."));
        let text = fs::read_to_string(start).ok()?;
        let manifest = parse_manifest(&text, root).ok()?;
        return Some((root.to_path_buf(), manifest));
    }
    let mut cur = start.parent();
    for _ in 0..4 {
        let Some(dir) = cur else { break };
        let m = dir.join("ia.toml");
        if m.is_file() {
            let text = fs::read_to_string(&m).ok()?;
            let manifest = parse_manifest(&text, dir).ok()?;
            return Some((dir.to_path_buf(), manifest));
        }
        cur = dir.parent();
    }
    None
}

/// Load a `.ia` file, `ia.toml`, or project directory from disk and resolve all `use` imports.
pub fn load_from_path(path: &Path) -> Result<LoadedProject, String> {
    load_from_path_with_options(path, false)
}

/// Load a `.ia` file, `ia.toml`, or project directory, optionally keeping tests from local modules.
pub fn load_from_path_with_options(
    path: &Path,
    include_local_tests: bool,
) -> Result<LoadedProject, String> {
    let manifest_info = find_manifest(path);
    let entry_path = if path.is_dir() {
        if let Some((ref root, ref m)) = manifest_info {
            root.join(&m.entry)
        } else {
            return Err(format!(
                "directory `{}` does not contain an `ia.toml` manifest",
                path.display()
            ));
        }
    } else if path.file_name().and_then(|s| s.to_str()) == Some("ia.toml") {
        let (ref root, ref m) = manifest_info
            .clone()
            .ok_or_else(|| format!("failed to parse `{}`", path.display()))?;
        root.join(&m.entry)
    } else {
        path.to_path_buf()
    };

    let entry_source = fs::read_to_string(&entry_path)
        .map_err(|e| format!("failed to read `{}`: {e}", entry_path.display()))?;
    let entry_file = entry_path.display().to_string();

    let project_root = manifest_info.as_ref().map(|(r, _)| r.clone());
    let manifest = manifest_info.map(|(_, m)| m);
    let deps = manifest
        .as_ref()
        .map(|m| m.dependencies.clone())
        .unwrap_or_default();

    let mut loaded = resolve_with_loader_opts(
        &entry_file,
        &entry_source,
        include_local_tests,
        |mod_path, from_file| {
            let mut searched = Vec::new();
            let mut candidates = Vec::new();
            let from_dir = Path::new(from_file)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));

            let rel: PathBuf = mod_path.iter().collect();
            candidates.push(from_dir.join(&rel).with_extension("ia"));
            candidates.push(from_dir.join(&rel).join("mod.ia"));

            if let Some(ref root) = project_root {
                candidates.push(root.join("src").join(&rel).with_extension("ia"));
                candidates.push(root.join("src").join(&rel).join("mod.ia"));
            }

            if let Some(first) = mod_path.first()
                && let Some(dep_dir) = deps.get(first)
            {
                if mod_path.len() == 1 {
                    candidates.push(dep_dir.join("src").join("lib.ia"));
                    candidates.push(dep_dir.join("lib.ia"));
                } else {
                    let tail: PathBuf = mod_path[1..].iter().collect();
                    candidates.push(dep_dir.join("src").join(&tail).with_extension("ia"));
                    candidates.push(dep_dir.join("src").join(&tail).join("mod.ia"));
                }
            }

            for cand in candidates {
                let s = cand.display().to_string();
                if cand.is_file() {
                    let src = fs::read_to_string(&cand)
                        .map_err(|e| vec![format!("failed to read `{s}`: {e}")])?;
                    return Ok((s, src));
                }
                searched.push(s);
            }
            Err(searched)
        },
    );
    loaded.manifest = manifest;
    Ok(loaded)
}

/// Resolve multi-file `use` imports in memory using a custom module loader callback.
pub fn resolve_with_loader<F>(entry_file: &str, entry_source: &str, loader: F) -> LoadedProject
where
    F: FnMut(&[String], &str) -> Result<(String, String), Vec<String>>,
{
    resolve_with_loader_opts(entry_file, entry_source, false, loader)
}

pub fn resolve_with_loader_opts<F>(
    entry_file: &str,
    entry_source: &str,
    include_dep_tests: bool,
    mut loader: F,
) -> LoadedProject
where
    F: FnMut(&[String], &str) -> Result<(String, String), Vec<String>>,
{
    let mut resolver = ModuleResolver {
        loader: &mut loader,
        include_dep_tests,
        sources: HashMap::new(),
        diagnostics: Vec::new(),
        loaded_modules: HashMap::new(),
        loading_stack: Vec::new(),
        order: Vec::new(),
    };
    resolver.sources.insert(entry_file.to_string(), entry_source.to_string());
    let entry_key = resolver.process_module(entry_file, entry_source, None, true);

    let mut merged_items = Vec::new();
    for key in &resolver.order {
        if let Some(m) = resolver.loaded_modules.get(key) {
            let is_entry = key == &entry_key;
            for item in &m.final_items {
                if matches!(item, Item::Test(_)) && !is_entry && !resolver.include_dep_tests {
                    continue;
                }
                if matches!(item, Item::Use(_)) {
                    continue;
                }
                merged_items.push(item.clone());
            }
        }
    }

    LoadedProject {
        entry_file: entry_file.to_string(),
        entry_source: entry_source.to_string(),
        sources: resolver.sources,
        program: Program {
            items: merged_items,
        },
        diagnostics: resolver.diagnostics,
        manifest: None,
    }
}

struct ProcessedModule {
    raw_items: Vec<Item>,
    pub_items: HashSet<String>,
    all_items: HashSet<String>,
    exported_fns: HashSet<String>,
    final_items: Vec<Item>,
    exposed_names: HashSet<String>,
    used_wildcard: bool,
}

struct ModuleResolver<'a, F> {
    loader: &'a mut F,
    include_dep_tests: bool,
    sources: HashMap<String, String>,
    diagnostics: Vec<Diagnostic>,
    loaded_modules: HashMap<String, ProcessedModule>,
    loading_stack: Vec<String>,
    order: Vec<String>,
}

impl<'a, F> ModuleResolver<'a, F>
where
    F: FnMut(&[String], &str) -> Result<(String, String), Vec<String>>,
{
    fn process_module(
        &mut self,
        file: &str,
        source: &str,
        _mod_alias: Option<&str>,
        is_entry: bool,
    ) -> String {
        let canonical = normalize_key(file);
        if self.loaded_modules.contains_key(&canonical) {
            return canonical;
        }
        self.loading_stack.push(canonical.clone());

        let parsed = ia_parser::parse(source, file);
        self.diagnostics.extend(parsed.diagnostics);

        let mut pub_items = HashSet::new();
        let mut all_items = HashSet::new();
        let mut exported_fns = HashSet::new();
        for item in &parsed.program.items {
            if let Some((name, is_pub, is_fn)) = item_decl_info(item) {
                all_items.insert(name.clone());
                if is_pub {
                    pub_items.insert(name.clone());
                    if is_fn {
                        exported_fns.insert(name);
                    }
                }
            }
        }

        let mut module_aliases: HashMap<String, HashSet<String>> = HashMap::new();

        for item in &parsed.program.items {
            let Item::Use(u) = item else { continue };
            let resolved = self.resolve_use(u, file);
            if let Some((dep_key, alias, dep_fns)) = resolved
                && let Some(a) = alias
            {
                module_aliases.insert(a, dep_fns);
                let _ = dep_key;
            }
        }

        let mut items = parsed.program.items;
        if !module_aliases.is_empty() {
            for it in &mut items {
                rewrite_module_calls_in_item(it, &module_aliases);
            }
        }

        self.loading_stack.pop();

        let mod_idx = self.order.len();
        self.order.push(canonical.clone());

        let mut final_items = items.clone();
        if !is_entry {
            // By default (before imports specify selective/wildcard), prepare metadata;
            // final mangling happens once we see whether importers used wildcard or selective.
            let mangle_prefix = format!("__m{mod_idx}__");
            let mut rename_map = HashMap::new();
            for name in &all_items {
                if !pub_items.contains(name) {
                    rename_map.insert(name.clone(), format!("{mangle_prefix}{name}"));
                }
            }
            if !rename_map.is_empty() {
                for it in &mut final_items {
                    rename_item_decls_and_refs(it, &rename_map);
                }
            }
        }

        self.loaded_modules.insert(
            canonical.clone(),
            ProcessedModule {
                raw_items: items,
                pub_items,
                all_items,
                exported_fns,
                final_items,
                exposed_names: HashSet::new(),
                used_wildcard: is_entry,
            },
        );
        canonical
    }

    fn resolve_use(
        &mut self,
        u: &UseDecl,
        from_file: &str,
    ) -> Option<(String, Option<String>, HashSet<String>)> {
        let mut target_path = u.path.clone();
        let mut requested_items = u.items.clone();
        let mut alias: Option<String> = None;

        let load_res = (self.loader)(&target_path, from_file);
        let (dep_file, dep_src) = match load_res {
            Ok(found) => {
                if requested_items.is_empty() {
                    alias = target_path.last().cloned();
                }
                found
            }
            Err(searched_full) => {
                if u.items.is_empty() && u.path.len() >= 2 {
                    let parent = &u.path[..u.path.len() - 1];
                    match (self.loader)(parent, from_file) {
                        Ok(found) => {
                            requested_items.push(u.path.last().unwrap().clone());
                            target_path = parent.to_vec();
                            found
                        }
                        Err(mut searched_parent) => {
                            let mut all = searched_full;
                            all.append(&mut searched_parent);
                            self.emit_module_not_found(u, from_file, &all);
                            return None;
                        }
                    }
                } else {
                    self.emit_module_not_found(u, from_file, &searched_full);
                    return None;
                }
            }
        };

        let dep_key = normalize_key(&dep_file);
        if self.loading_stack.contains(&dep_key) {
            let mut chain = self.loading_stack.clone();
            chain.push(dep_key);
            self.diagnostics.push(
                Diagnostic::error(
                    "E0504",
                    DiagnosticCategory::NameResolution,
                    from_file,
                    u.span,
                    format!("circular `use` import detected: {}", chain.join(" -> ")),
                )
                .with_spec_ref("SKILL.md#modules"),
            );
            return None;
        }

        self.sources.insert(dep_file.clone(), dep_src.clone());
        let key = self.process_module(&dep_file, &dep_src, alias.as_deref(), false);

        let dep_mod = self.loaded_modules.get(&key)?;
        let pub_items = dep_mod.pub_items.clone();
        let all_items = dep_mod.all_items.clone();
        let exported_fns = dep_mod.exported_fns.clone();

        if requested_items.is_empty() {
            if let Some(m) = self.loaded_modules.get_mut(&key) {
                m.used_wildcard = true;
            }
            return Some((key, alias, exported_fns));
        }

        let pub_vec: Vec<&str> = pub_items.iter().map(String::as_str).collect();
        for sym in &requested_items {
            if !all_items.contains(sym) {
                let alts = closest_matches(sym, pub_vec.iter().copied(), 3);
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0503",
                        DiagnosticCategory::NameResolution,
                        from_file,
                        u.span,
                        format!(
                            "symbol `{sym}` not found in module `{}`",
                            target_path.join("::")
                        ),
                    )
                    .with_alternatives(alts)
                    .with_spec_ref("SKILL.md#modules"),
                );
            } else if !pub_items.contains(sym) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0502",
                        DiagnosticCategory::NameResolution,
                        from_file,
                        u.span,
                        format!(
                            "symbol `{sym}` in module `{}` is private (mark it `pub` to import)",
                            target_path.join("::")
                        ),
                    )
                    .with_spec_ref("SKILL.md#modules"),
                );
            } else if let Some(m) = self.loaded_modules.get_mut(&key) {
                m.exposed_names.insert(sym.clone());
            }
        }

        // Re-mangle non-exposed items if module was only imported selectively
        if let Some(idx) = self.order.iter().position(|k| k == &key)
            && let Some(m) = self.loaded_modules.get_mut(&key)
            && !m.used_wildcard
        {
            let mangle_prefix = format!("__m{idx}__");
            let mut rename_map = HashMap::new();
            for name in &m.all_items {
                if !m.exposed_names.contains(name) {
                    rename_map.insert(name.clone(), format!("{mangle_prefix}{name}"));
                }
            }
            let mut items = m.raw_items.clone();
            if !rename_map.is_empty() {
                for it in &mut items {
                    rename_item_decls_and_refs(it, &rename_map);
                }
            }
            m.final_items = items;
        }

        Some((key, alias, exported_fns))
    }

    fn emit_module_not_found(&mut self, u: &UseDecl, from_file: &str, searched: &[String]) {
        self.diagnostics.push(
            Diagnostic::error(
                "E0501",
                DiagnosticCategory::NameResolution,
                from_file,
                u.span,
                format!(
                    "module `{}` not found (searched: {})",
                    u.path.join("::"),
                    searched.join(", ")
                ),
            )
            .with_spec_ref("SKILL.md#modules"),
        );
    }
}

fn normalize_key(path: &str) -> String {
    Path::new(path)
        .canonicalize()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| path.replace('\\', "/"))
}

fn item_decl_info(item: &Item) -> Option<(String, bool, bool)> {
    match item {
        Item::Fn(f) => Some((f.name.clone(), f.is_pub, true)),
        Item::Struct(s) => Some((s.name.clone(), s.is_pub, false)),
        Item::Enum(e) => Some((e.name.clone(), e.is_pub, false)),
        Item::TypeAlias(t) => Some((t.name.clone(), t.is_pub, false)),
        Item::Trait(tr) => Some((tr.name.clone(), tr.is_pub, false)),
        Item::ExternFn(ef) => Some((ef.name.clone(), ef.is_pub, true)),
        Item::Impl(_) | Item::Use(_) | Item::Test(_) => None,
    }
}

fn rewrite_module_calls_in_item(item: &mut Item, aliases: &HashMap<String, HashSet<String>>) {
    match item {
        Item::Fn(f) => {
            for c in &mut f.contracts {
                match c {
                    Contract::Requires { expr, .. } | Contract::Ensures { expr, .. } => {
                        rewrite_module_calls_in_expr(expr, aliases);
                    }
                }
            }
            rewrite_module_calls_in_block(&mut f.body, aliases);
        }
        Item::Impl(imp) => {
            for m in &mut imp.methods {
                rewrite_module_calls_in_block(&mut m.body, aliases);
            }
        }
        Item::Test(t) => rewrite_module_calls_in_block(&mut t.body, aliases),
        _ => {}
    }
}

fn rewrite_module_calls_in_block(block: &mut Block, aliases: &HashMap<String, HashSet<String>>) {
    for st in &mut block.stmts {
        match &mut st.kind {
            StmtKind::Let { value, .. } => rewrite_module_calls_in_expr(value, aliases),
            StmtKind::Assign { target, value } => {
                rewrite_module_calls_in_expr(target, aliases);
                rewrite_module_calls_in_expr(value, aliases);
            }
            StmtKind::Return(Some(e)) => rewrite_module_calls_in_expr(e, aliases),
            StmtKind::For { iter, body, .. } => {
                rewrite_module_calls_in_expr(iter, aliases);
                rewrite_module_calls_in_block(body, aliases);
            }
            StmtKind::While { cond, body } => {
                rewrite_module_calls_in_expr(cond, aliases);
                rewrite_module_calls_in_block(body, aliases);
            }
            StmtKind::Assert { cond, .. } => rewrite_module_calls_in_expr(cond, aliases),
            StmtKind::Expr(e) => rewrite_module_calls_in_expr(e, aliases),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }
    if let Some(t) = &mut block.tail_expr {
        rewrite_module_calls_in_expr(t, aliases);
    }
}

fn rewrite_module_calls_in_expr(expr: &mut Expr, aliases: &HashMap<String, HashSet<String>>) {
    match &mut expr.kind {
        ExprKind::EnumLit {
            enum_name,
            type_args,
            variant,
            args,
        } => {
            for a in args.iter_mut() {
                rewrite_module_calls_in_expr(a, aliases);
            }
            if let Some(fns) = aliases.get(enum_name)
                && fns.contains(variant)
            {
                let callee = Box::new(Expr {
                    kind: ExprKind::Ident(variant.clone()),
                    span: expr.span,
                });
                let moved_targs = std::mem::take(type_args);
                let moved_args = std::mem::take(args);
                expr.kind = ExprKind::Call {
                    callee,
                    type_args: moved_targs,
                    args: moved_args,
                };
            }
        }
        ExprKind::Binary { left, right, .. } => {
            rewrite_module_calls_in_expr(left, aliases);
            rewrite_module_calls_in_expr(right, aliases);
        }
        ExprKind::Unary { operand, .. }
        | ExprKind::Ok(operand)
        | ExprKind::Err(operand)
        | ExprKind::Some(operand)
        | ExprKind::Try(operand) => rewrite_module_calls_in_expr(operand, aliases),
        ExprKind::Call { callee, args, .. } => {
            rewrite_module_calls_in_expr(callee, aliases);
            for a in args {
                rewrite_module_calls_in_expr(a, aliases);
            }
        }
        ExprKind::Closure { body, .. } => rewrite_module_calls_in_expr(body, aliases),
        ExprKind::Field { target, .. } => rewrite_module_calls_in_expr(target, aliases),
        ExprKind::Index { target, index } => {
            rewrite_module_calls_in_expr(target, aliases);
            rewrite_module_calls_in_expr(index, aliases);
        }
        ExprKind::StructLit { fields, .. } => {
            for (_, v) in fields {
                rewrite_module_calls_in_expr(v, aliases);
            }
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            rewrite_module_calls_in_expr(cond, aliases);
            rewrite_module_calls_in_block(then_branch, aliases);
            if let Some(el) = else_branch {
                rewrite_module_calls_in_expr(el, aliases);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            rewrite_module_calls_in_expr(scrutinee, aliases);
            for arm in arms {
                if let Some(g) = &mut arm.guard {
                    rewrite_module_calls_in_expr(g, aliases);
                }
                rewrite_module_calls_in_expr(&mut arm.body, aliases);
            }
        }
        ExprKind::Block(b) => rewrite_module_calls_in_block(b, aliases),
        ExprKind::Range { start, end } => {
            rewrite_module_calls_in_expr(start, aliases);
            rewrite_module_calls_in_expr(end, aliases);
        }
        ExprKind::ListLit(items) => {
            for it in items {
                rewrite_module_calls_in_expr(it, aliases);
            }
        }
        ExprKind::FormatStr(parts) => {
            for p in parts {
                if let FormatPart::Expr(e) = p {
                    rewrite_module_calls_in_expr(e, aliases);
                }
            }
        }
        _ => {}
    }
}

fn rename_item_decls_and_refs(item: &mut Item, map: &HashMap<String, String>) {
    match item {
        Item::Fn(f) => rename_fn_decl(f, map),
        Item::Struct(s) => {
            if let Some(new) = map.get(&s.name) {
                s.name = new.clone();
            }
            for f in &mut s.fields {
                rename_type_expr(&mut f.ty, map);
            }
        }
        Item::Enum(e) => {
            if let Some(new) = map.get(&e.name) {
                e.name = new.clone();
            }
            for v in &mut e.variants {
                for f in &mut v.fields {
                    rename_type_expr(f, map);
                }
            }
        }
        Item::TypeAlias(t) => {
            if let Some(new) = map.get(&t.name) {
                t.name = new.clone();
            }
            rename_type_expr(&mut t.target, map);
        }
        Item::Trait(tr) => {
            if let Some(new) = map.get(&tr.name) {
                tr.name = new.clone();
            }
            for m in &mut tr.methods {
                for p in &mut m.params {
                    rename_type_expr(&mut p.ty, map);
                }
                if let Some(rt) = &mut m.return_type {
                    rename_type_expr(rt, map);
                }
                if let Some(b) = &mut m.default_body {
                    rename_block(b, map, &HashSet::new());
                }
            }
        }
        Item::Impl(imp) => {
            if let Some(tr) = &mut imp.trait_name
                && let Some(new) = map.get(tr)
            {
                *tr = new.clone();
            }
            rename_type_expr(&mut imp.target_type, map);
            for m in &mut imp.methods {
                rename_fn_decl(m, map);
            }
        }
        Item::ExternFn(ef) => {
            if let Some(new) = map.get(&ef.name) {
                ef.name = new.clone();
            }
            for p in &mut ef.params {
                rename_type_expr(&mut p.ty, map);
            }
            if let Some(rt) = &mut ef.return_type {
                rename_type_expr(rt, map);
            }
        }
        Item::Test(t) => rename_block(&mut t.body, map, &HashSet::new()),
        Item::Use(_) => {}
    }
}

fn rename_fn_decl(f: &mut FnDecl, map: &HashMap<String, String>) {
    if let Some(new) = map.get(&f.name) {
        f.name = new.clone();
    }
    let mut locals = HashSet::new();
    for p in &mut f.params {
        locals.insert(p.name.clone());
        rename_type_expr(&mut p.ty, map);
    }
    if let Some(rt) = &mut f.return_type {
        rename_type_expr(rt, map);
    }
    for c in &mut f.contracts {
        match c {
            Contract::Requires { expr, .. } => rename_expr(expr, map, &locals),
            Contract::Ensures { binding, expr, .. } => {
                let mut clocals = locals.clone();
                if let Some(b) = binding {
                    clocals.insert(b.clone());
                }
                rename_expr(expr, map, &clocals);
            }
        }
    }
    rename_block(&mut f.body, map, &locals);
}

fn rename_type_expr(ty: &mut TypeExpr, map: &HashMap<String, String>) {
    match &mut ty.kind {
        TypeExprKind::Named(n) => {
            if let Some(new) = map.get(n) {
                *n = new.clone();
            }
        }
        TypeExprKind::Generic { name, args } => {
            if let Some(new) = map.get(name) {
                *name = new.clone();
            }
            for a in args {
                rename_type_expr(a, map);
            }
        }
        TypeExprKind::Fn { params, ret, .. } => {
            for p in params {
                rename_type_expr(p, map);
            }
            rename_type_expr(ret, map);
        }
        TypeExprKind::Unit => {}
    }
}

fn rename_block(block: &mut Block, map: &HashMap<String, String>, outer_locals: &HashSet<String>) {
    let mut locals = outer_locals.clone();
    for st in &mut block.stmts {
        match &mut st.kind {
            StmtKind::Let {
                name, ty, value, ..
            } => {
                if let Some(t) = ty {
                    rename_type_expr(t, map);
                }
                rename_expr(value, map, &locals);
                locals.insert(name.clone());
            }
            StmtKind::Assign { target, value } => {
                rename_expr(target, map, &locals);
                rename_expr(value, map, &locals);
            }
            StmtKind::Return(Some(e)) => rename_expr(e, map, &locals),
            StmtKind::For { var, iter, body } => {
                rename_expr(iter, map, &locals);
                let mut flocals = locals.clone();
                flocals.insert(var.clone());
                rename_block(body, map, &flocals);
            }
            StmtKind::While { cond, body } => {
                rename_expr(cond, map, &locals);
                rename_block(body, map, &locals);
            }
            StmtKind::Assert { cond, .. } => rename_expr(cond, map, &locals),
            StmtKind::Expr(e) => rename_expr(e, map, &locals),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
        }
    }
    if let Some(t) = &mut block.tail_expr {
        rename_expr(t, map, &locals);
    }
}

fn rename_expr(expr: &mut Expr, map: &HashMap<String, String>, locals: &HashSet<String>) {
    match &mut expr.kind {
        ExprKind::Ident(n) => {
            if !locals.contains(n)
                && let Some(new) = map.get(n)
            {
                *n = new.clone();
            }
        }
        ExprKind::Binary { left, right, .. } => {
            rename_expr(left, map, locals);
            rename_expr(right, map, locals);
        }
        ExprKind::Unary { operand, .. }
        | ExprKind::Ok(operand)
        | ExprKind::Err(operand)
        | ExprKind::Some(operand)
        | ExprKind::Try(operand) => rename_expr(operand, map, locals),
        ExprKind::Call {
            callee,
            type_args,
            args,
        } => {
            rename_expr(callee, map, locals);
            for t in type_args {
                rename_type_expr(t, map);
            }
            for a in args {
                rename_expr(a, map, locals);
            }
        }
        ExprKind::Closure { params, ret, body } => {
            let mut clocals = locals.clone();
            for (pname, pty) in params {
                clocals.insert(pname.clone());
                if let Some(t) = pty {
                    rename_type_expr(t, map);
                }
            }
            if let Some(r) = ret {
                rename_type_expr(r, map);
            }
            rename_expr(body, map, &clocals);
        }
        ExprKind::Field { target, .. } => rename_expr(target, map, locals),
        ExprKind::Index { target, index } => {
            rename_expr(target, map, locals);
            rename_expr(index, map, locals);
        }
        ExprKind::StructLit {
            name,
            type_args,
            fields,
        } => {
            if let Some(new) = map.get(name) {
                *name = new.clone();
            }
            for t in type_args {
                rename_type_expr(t, map);
            }
            for (_, v) in fields {
                rename_expr(v, map, locals);
            }
        }
        ExprKind::EnumLit {
            enum_name,
            type_args,
            args,
            ..
        } => {
            if let Some(new) = map.get(enum_name) {
                *enum_name = new.clone();
            }
            for t in type_args {
                rename_type_expr(t, map);
            }
            for a in args {
                rename_expr(a, map, locals);
            }
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            rename_expr(cond, map, locals);
            rename_block(then_branch, map, locals);
            if let Some(el) = else_branch {
                rename_expr(el, map, locals);
            }
        }
        ExprKind::Match { scrutinee, arms } => {
            rename_expr(scrutinee, map, locals);
            for arm in arms {
                let mut al = locals.clone();
                rename_pattern(&mut arm.pattern, map, &mut al);
                if let Some(g) = &mut arm.guard {
                    rename_expr(g, map, &al);
                }
                rename_expr(&mut arm.body, map, &al);
            }
        }
        ExprKind::Block(b) => rename_block(b, map, locals),
        ExprKind::Range { start, end } => {
            rename_expr(start, map, locals);
            rename_expr(end, map, locals);
        }
        ExprKind::ListLit(items) => {
            for it in items {
                rename_expr(it, map, locals);
            }
        }
        ExprKind::FormatStr(parts) => {
            for p in parts {
                if let FormatPart::Expr(e) = p {
                    rename_expr(e, map, locals);
                }
            }
        }
        _ => {}
    }
}

fn rename_pattern(pat: &mut Pattern, map: &HashMap<String, String>, locals: &mut HashSet<String>) {
    match &mut pat.kind {
        PatternKind::Ident(n) => {
            locals.insert(n.clone());
        }
        PatternKind::Ok(inner) | PatternKind::Err(inner) | PatternKind::Some(inner) => {
            rename_pattern(inner, map, locals);
        }
        PatternKind::EnumVariant {
            enum_name, args, ..
        } => {
            if let Some(new) = map.get(enum_name) {
                *enum_name = new.clone();
            }
            for a in args {
                rename_pattern(a, map, locals);
            }
        }
        PatternKind::Struct { name, fields } => {
            if let Some(new) = map.get(name) {
                *name = new.clone();
            }
            for (_, fp) in fields {
                rename_pattern(fp, map, locals);
            }
        }
        _ => {}
    }
}

/// Scaffold a new IA project directory with `ia.toml`, `src/main.ia`, and `src/math.ia`.
pub fn scaffold_new_project(dir: &Path) -> Result<(), String> {
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("ia_app")
        .to_string();
    fs::create_dir_all(dir.join("src")).map_err(|e| format!("create dir failed: {e}"))?;
    let toml = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"src/main.ia\"\n\n[dependencies]\n"
    );
    let math_ia = r#"pub struct Vec2 {
    x: i64,
    y: i64,
}

pub fn clamp_add(a: i64, b: i64, limit: i64) -> i64 [pure]
    requires(limit >= 0)
    ensures(r => r <= limit)
{
    min(a + b, limit)
}
"#;
    let main_ia = format!(
        r#"use math::{{Vec2, clamp_add}}

pub fn main() [io] {{
    let p = Vec2 {{ x: 3, y: 4 }}
    let sum = clamp_add(p.x, p.y, 10)
    println(f"Project {name}: sum = {{sum}}")
}}

test "math import works" {{
    assert clamp_add(3, 4, 10) == 7
    assert clamp_add(8, 5, 10) == 10
}}
"#
    );
    fs::write(dir.join("ia.toml"), toml).map_err(|e| e.to_string())?;
    fs::write(dir.join("src").join("math.ia"), math_ia).map_err(|e| e.to_string())?;
    fs::write(dir.join("src").join("main.ia"), main_ia).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_multi_file_imports_and_private_mangling() {
        let entry = r#"
use math::{add, Pair}
fn helper() -> i64 [pure] { 99 }
pub fn run() -> i64 [pure] {
    let p = Pair { a: 3, b: 4 }
    add(p.a, p.b) + helper()
}
"#;
        let math_src = r#"
fn helper(x: i64) -> i64 [pure] { x * 10 }
pub struct Pair { a: i64, b: i64 }
pub fn add(x: i64, y: i64) -> i64 [pure] { helper(x) + y }
"#;
        let loaded = resolve_with_loader("src/main.ia", entry, |path, _| {
            if path == ["math"] {
                Ok(("src/math.ia".into(), math_src.into()))
            } else {
                Err(vec!["src/math.ia".into()])
            }
        });
        assert!(loaded.diagnostics.is_empty(), "diags: {:?}", loaded.diagnostics);
        assert!(loaded.program.items.iter().any(|it| matches!(it, Item::Struct(s) if s.name == "Pair")));
    }

    #[test]
    fn reports_private_missing_cycle_and_not_found_diagnostics() {
        let entry = "use secret::{hidden, ad}";
        let secret = "fn hidden() -> i64 [pure] { 1 }\npub fn add() -> i64 [pure] { 2 }";
        let loaded = resolve_with_loader("main.ia", entry, |path, _| {
            if path == ["secret"] {
                Ok(("secret.ia".into(), secret.into()))
            } else {
                Err(vec!["secret.ia".into()])
            }
        });
        let codes: Vec<&str> = loaded.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(codes.contains(&"E0502"), "expected E0502: {codes:?}");
        assert!(codes.contains(&"E0503"), "expected E0503: {codes:?}");

        let cyc = resolve_with_loader("a.ia", "use b", |path, _| {
            if path == ["b"] {
                Ok(("b.ia".into(), "use a".into()))
            } else if path == ["a"] {
                Ok(("a.ia".into(), "use b".into()))
            } else {
                Err(vec![])
            }
        });
        assert!(cyc.diagnostics.iter().any(|d| d.code == "E0504"));

        let missing = resolve_with_loader("a.ia", "use missing_mod", |_, _| {
            Err(vec!["missing_mod.ia".into()])
        });
        assert!(missing.diagnostics.iter().any(|d| d.code == "E0501"));
    }

    #[test]
    fn parses_ia_toml_manifest() {
        let toml = r#"
# Project manifest
[package]
name = "demo_app"
version = "0.2.0"
entry = "src/app.ia"

[dependencies]
utils = { path = "../utils" }
"#;
        let m = parse_manifest(toml, Path::new("/proj")).expect("manifest");
        assert_eq!(m.name, "demo_app");
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.entry, PathBuf::from("src/app.ia"));
        assert_eq!(m.dependencies.get("utils").unwrap(), Path::new("/proj/../utils"));
    }
}
