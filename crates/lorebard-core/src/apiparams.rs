//! What a NestJS handler reads from the request: path, query, body and header parameters.
//!
//! * The names come from the handler's own decorators: `@Param("id")`, `@Query("page")`,
//!   `@Body() body: CreateDto`.
//! * A DTO is opened to its fields when its shape is written down in the repo: a class with
//!   properties (class-validator style, `PartialType` / `PickType` / `OmitType` / `IntersectionType`
//!   included), an interface, a type literal, or a zod schema behind `createZodDto(…)` /
//!   `z.infer<typeof …>` with `.extend` / `.merge` / `.pick` / `.omit` / `.partial`.
//!
//! Nothing is guessed. A shape that can't be read (a union, a schema built by a function, a name
//! with several definitions, `any`) is reported as unknown with the reason; a handler that takes the
//! raw request says so, because it may read more than its decorators show.

use crate::apilinks::{close, decorator_stacks, ident_at, literals, skip_str, skip_ws};
use crate::deadcode::{is_ident, keyword_at, normalize};
use crate::util::clip;
use serde::Serialize;
use std::collections::HashMap;

const MAX_DEPTH: u8 = 8;
const TYPE_CLIP: usize = 60;
/// Types that say nothing about the fields inside.
const OPAQUE: &[&str] = &["any", "unknown", "object", "string", "number", "boolean", "never", "void", "Buffer"];
const MODIFIERS: &[&str] =
    &["public", "private", "protected", "readonly", "static", "declare", "override", "abstract", "async", "get", "set"];
/// Schema methods that keep the set of fields as it is.
const ZOD_NEUTRAL: &[&str] = &[
    "strict",
    "strip",
    "passthrough",
    "loose",
    "refine",
    "superRefine",
    "describe",
    "meta",
    "readonly",
    "brand",
    "check",
    "transform",
    "pipe",
    "optional",
    "nullable",
    "nullish",
    "default",
];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Field {
    pub name: String,
    /// As the code spells it: a TypeScript type, a zod kind (`string`, `enum: a | b`) or the name of
    /// a schema helper. `None` when the code doesn't say.
    pub ty: Option<String>,
    /// `None` when the code doesn't show whether the field may be left out.
    pub optional: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Known {
    /// The handler declares nothing of this kind.
    #[default]
    None,
    /// Every field is listed.
    Known,
    /// Some fields are listed, the rest could not be read; see `note`.
    Partial,
    /// The handler takes it, but its shape could not be read; see `note`.
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ParamSet {
    pub status: Known,
    /// The declared type, when the handler takes the whole query or body as one object.
    pub dto: Option<String>,
    pub fields: Vec<Field>,
    /// Why the shape is not (fully) known.
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Params {
    /// From the route path itself, so always complete.
    pub path: Vec<Field>,
    pub query: ParamSet,
    pub body: ParamSet,
    /// Headers read by name with `@Headers("x")`.
    pub headers: Vec<Field>,
    /// The handler takes an uploaded file.
    pub upload: bool,
    /// The handler takes the raw request (`@Req()`), so it may read more than is declared.
    pub raw_request: bool,
}

/// One decorated argument of a handler.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Arg {
    decorator: String,
    /// `"id"` of `@Param("id")`.
    key: Option<String>,
    ty: Option<String>,
    optional: bool,
}

/// Splits at `sep` outside strings and brackets; with `angles`, outside `<…>` too.
fn split_top(s: &str, sep: u8, angles: bool) -> Vec<&str> {
    let b = s.as_bytes();
    let (mut out, mut start, mut i, mut depth) = (Vec::new(), 0, 0, 0i32);
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' | b'`' => {
                i = skip_str(b, i);
                continue;
            }
            b'(' | b'[' | b'{' => {
                i = close(b, i);
            }
            b'<' if angles => depth += 1,
            b'>' if angles && depth > 0 && i > 0 && b[i - 1] != b'=' => depth -= 1,
            c if c == sep && depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < s.len() {
        out.push(&s[start.min(s.len())..]);
    }
    out
}

fn squeeze(s: &str) -> String {
    clip(&s.split_whitespace().collect::<Vec<_>>().join(" "), TYPE_CLIP)
}

/// The decorated arguments of the handler whose name ends at `name_end`.
pub(crate) fn handler_args(code: &str, name_end: usize) -> Vec<Arg> {
    let b = code.as_bytes();
    let mut open = skip_ws(b, name_end);
    if b.get(open) == Some(&b'<') {
        // `run<T>(`
        open = code[open..].find('(').map_or(b.len(), |p| open + p);
    }
    if b.get(open) != Some(&b'(') {
        return Vec::new();
    }
    let list = &code[open + 1..close(b, open).min(b.len())];
    let mut out = Vec::new();
    for part in split_top(list, b',', true) {
        let part = part.trim();
        let Some((stack, target)) = decorator_stacks(part).into_iter().next() else { continue };
        let pb = part.as_bytes();
        let mut i = target;
        let mut name = ident_at(part, i);
        while MODIFIERS.contains(&name) {
            i = skip_ws(pb, i + name.len());
            name = ident_at(part, i);
        }
        i = skip_ws(pb, i + name.len());
        let optional = pb.get(i) == Some(&b'?');
        i = skip_ws(pb, i + usize::from(optional));
        let ty = (pb.get(i) == Some(&b':'))
            .then(|| split_top(&part[i + 1..], b'=', true).first().map(|t| squeeze(t)))
            .flatten()
            .filter(|t| !t.is_empty());
        for d in stack {
            let key = d.args.trim_start().starts_with(['\'', '"', '`']).then(|| literals(d.args).into_iter().next());
            out.push(Arg { decorator: d.name.to_string(), key: key.flatten(), ty: ty.clone(), optional });
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Class,
    Interface,
    Type,
    Const,
}

#[derive(Debug, Clone, Copy)]
struct Decl {
    file: usize,
    /// Offset right after the declared name.
    after: usize,
    kind: Kind,
}

type Shape = Result<Vec<Field>, String>;

/// The declarations of one repo that can describe a request: classes, interfaces, type aliases and
/// the constants of files that use zod.
pub(crate) struct Dtos<'a> {
    files: &'a [(String, String)],
    by_path: HashMap<String, usize>,
    decls: HashMap<&'a str, Vec<Decl>>,
}

impl<'a> Dtos<'a> {
    pub(crate) fn new(files: &'a [(String, String)]) -> Self {
        let mut out = Self { files, by_path: HashMap::new(), decls: HashMap::new() };
        // Client repos have no handlers to describe.
        if !files.iter().any(|(_, c)| c.contains("@Controller")) {
            return out;
        }
        for (file, (path, code)) in files.iter().enumerate() {
            let stem = path.rsplit_once('.').map_or(path.as_str(), |(s, _)| s);
            out.by_path.insert(stem.to_string(), file);
            let b = code.as_bytes();
            let kinds: &[(&str, Kind)] =
                &[("class", Kind::Class), ("interface", Kind::Interface), ("type", Kind::Type)];
            for (kw, kind) in kinds {
                for i in keyword_at(code, kw) {
                    let start = skip_ws(b, i + kw.len());
                    let name = ident_at(code, start);
                    let after = start + name.len();
                    let next = b.get(skip_ws(b, after)).copied();
                    if name.is_empty() || (*kind == Kind::Type && !matches!(next, Some(b'=' | b'<'))) {
                        continue;
                    }
                    out.decls.entry(name).or_default().push(Decl { file, after, kind: *kind });
                }
            }
            if !code.contains("z.") {
                continue;
            }
            for i in keyword_at(code, "const") {
                let start = skip_ws(b, i + 5);
                let name = ident_at(code, start);
                if !name.is_empty() {
                    out.decls.entry(name).or_default().push(Decl {
                        file,
                        after: start + name.len(),
                        kind: Kind::Const,
                    });
                }
            }
        }
        out
    }

    fn code(&self, file: usize) -> &'a str {
        &self.files[file].1
    }

    /// The file an import specifier names, when it is one of the repo's.
    fn resolve_spec(&self, from: usize, spec: &str) -> Option<usize> {
        let spec = spec.strip_suffix(".js").or_else(|| spec.strip_suffix(".ts")).unwrap_or(spec);
        let pick = |stem: &str| self.by_path.get(stem).or_else(|| self.by_path.get(&format!("{stem}/index"))).copied();
        if spec.starts_with('.') {
            let dir = self.files[from].0.rsplit_once('/').map_or("", |(d, _)| d);
            return pick(&normalize(&format!("{dir}/{spec}")));
        }
        // A path alias: `@/common/x`, `src/common/x`.
        let rest = spec.trim_start_matches("@/").trim_start_matches("~/").trim_start_matches("src/");
        let tail = format!("/{rest}");
        let mut hits = self
            .by_path
            .iter()
            .filter(|(p, _)| {
                let p = p.strip_suffix("/index").unwrap_or(p);
                p == rest || p.ends_with(&tail)
            })
            .map(|(_, i)| *i);
        let first = hits.next()?;
        hits.next().is_none().then_some(first)
    }

    /// Where `name`, as used in `from`, is declared: in that file, in the file it is imported from,
    /// or anywhere when the whole repo declares it once.
    fn locate(&self, from: usize, name: &str, kinds: &[Kind]) -> Result<Decl, String> {
        let all: Vec<Decl> =
            self.decls.get(name).into_iter().flatten().filter(|d| kinds.contains(&d.kind)).copied().collect();
        if let Some(d) = all.iter().find(|d| d.file == from) {
            return Ok(*d);
        }
        if let Some((spec, original)) = import_of(self.code(from), name) {
            if let Some(file) = self.resolve_spec(from, &spec) {
                let found = self
                    .decls
                    .get(original.as_str())
                    .into_iter()
                    .flatten()
                    .find(|d| d.file == file && kinds.contains(&d.kind));
                if let Some(d) = found {
                    return Ok(*d);
                }
            }
        }
        match all.as_slice() {
            [one] => Ok(*one),
            [] => Err(format!("`{name}` is not declared in this repo")),
            many => Err(format!("`{name}` has {} declarations and the import does not single one out", many.len())),
        }
    }

    /// The fields of a TypeScript type used as a query or a body.
    fn type_shape(&self, file: usize, ty: &str, depth: u8) -> Shape {
        let ty = ty.trim();
        if depth > MAX_DEPTH {
            return Err(format!("`{}` is nested too deep to follow", squeeze(ty)));
        }
        if ty.starts_with('{') {
            let end = close(ty.as_bytes(), 0);
            if ty[(end + 1).min(ty.len())..].trim().is_empty() {
                return Ok(members(&ty[1..end.min(ty.len())]));
            }
        }
        if let Some(inner) = ty.strip_prefix("Partial<").and_then(|t| t.strip_suffix('>')) {
            return self.type_shape(file, inner, depth + 1).map(all_optional);
        }
        // `z.infer<typeof schema>`, however it is wrapped over lines.
        let words: Vec<&str> = ty.split_whitespace().collect();
        let joined = words.join(" ").replace("< ", "<").replace(" >", ">");
        for wrap in ["z.infer<typeof ", "z.input<typeof ", "z.output<typeof "] {
            if let Some(schema) = joined.strip_prefix(wrap).and_then(|t| t.strip_suffix('>')) {
                return self.zod_shape(file, schema, depth + 1);
            }
        }
        if ty.is_empty() || !ty.chars().all(is_ident) {
            return Err(format!("the type `{}` is not a plain object", squeeze(ty)));
        }
        if OPAQUE.contains(&ty) {
            return Err(format!("typed `{ty}`"));
        }
        let d = self.locate(file, ty, &[Kind::Class, Kind::Interface, Kind::Type])?;
        let code = self.code(d.file);
        let b = code.as_bytes();
        match d.kind {
            Kind::Type => {
                let Some(eq) = find_top(b, d.after, b'=') else { return Err(format!("cannot read the type `{ty}`")) };
                self.type_shape(d.file, &code[eq + 1..expr_end(b, eq + 1)], depth + 1)
            }
            _ => {
                let Some(open) = find_top(b, d.after, b'{') else { return Err(format!("cannot read `{ty}`")) };
                let head = code[d.after..open].trim();
                let head = head.split(" implements ").next().unwrap_or(head).trim();
                let mut fields = Vec::new();
                if let Some(parents) = head.strip_prefix("extends") {
                    let parents = parents.trim();
                    let list = if d.kind == Kind::Interface { split_top(parents, b',', true) } else { vec![parents] };
                    for p in list {
                        merge(&mut fields, self.heritage(d.file, p.trim(), depth + 1)?);
                    }
                }
                merge(&mut fields, members(&code[open + 1..close(b, open).min(b.len())]));
                Ok(fields)
            }
        }
    }

    /// What a class inherits: another class, a zod DTO or one of Nest's mapped types.
    fn heritage(&self, file: usize, expr: &str, depth: u8) -> Shape {
        let Some(open) = expr.find('(') else { return self.type_shape(file, expr, depth) };
        let helper = expr[..open].trim();
        let end = close(expr.as_bytes(), open).min(expr.len());
        let args = split_top(&expr[open + 1..end], b',', false);
        let first = args.first().map(|a| a.trim()).unwrap_or("");
        let keys = || args.get(1).map(|a| literals(a)).unwrap_or_default();
        match helper {
            "createZodDto" => self.zod_shape(file, first, depth),
            "PartialType" => self.type_shape(file, first, depth).map(all_optional),
            "PickType" => self.type_shape(file, first, depth).map(|f| keep(f, &keys(), true)),
            "OmitType" => self.type_shape(file, first, depth).map(|f| keep(f, &keys(), false)),
            "IntersectionType" => {
                let mut fields = Vec::new();
                for a in &args {
                    merge(&mut fields, self.type_shape(file, a, depth)?);
                }
                Ok(fields)
            }
            _ => Err(format!("built by `{helper}(…)`")),
        }
    }

    fn zod_named(&self, file: usize, name: &str, depth: u8) -> Shape {
        let d = self.locate(file, name, &[Kind::Const])?;
        let code = self.code(d.file);
        let b = code.as_bytes();
        let Some(eq) = find_top(b, d.after, b'=') else { return Err(format!("cannot read the schema `{name}`")) };
        self.zod_shape(d.file, &code[eq + 1..expr_end(b, eq + 1)], depth + 1)
    }

    /// The fields of a zod object schema: `z.object({…})` or a named one, then its method chain.
    fn zod_shape(&self, file: usize, expr: &str, depth: u8) -> Shape {
        let expr = expr.trim();
        let b = expr.as_bytes();
        if depth > MAX_DEPTH {
            return Err(format!("the schema `{}` is nested too deep to follow", squeeze(expr)));
        }
        // `z.object(` may be split over lines: `z\n  .object(`.
        let dot = skip_ws(b, 1);
        let ctor = if expr.starts_with('z') && b.get(dot) == Some(&b'.') { ident_at(expr, dot + 1) } else { "" };
        let open = dot + 1 + ctor.len();
        let object = matches!(ctor, "object" | "strictObject" | "looseObject") && b.get(open) == Some(&b'(');
        let (mut fields, mut i) = if object {
            let end = close(b, open).min(b.len());
            (self.zod_object(file, &expr[open + 1..end], depth)?, end + 1)
        } else if expr.starts_with('{') {
            // A bare shape kept in a constant: `const shape = { a: z.string() }`.
            let end = close(b, 0).min(b.len());
            (self.zod_object(file, &expr[..(end + 1).min(b.len())], depth)?, end + 1)
        } else {
            let name = ident_at(expr, 0);
            if name.is_empty() || name == "z" {
                return Err(format!("the schema `{}` is not a plain z.object", squeeze(expr)));
            }
            (self.zod_named(file, name, depth)?, name.len())
        };
        loop {
            i = skip_ws(b, i);
            if i >= b.len() {
                return Ok(fields);
            }
            let method = if b[i] == b'.' { ident_at(expr, i + 1) } else { "" };
            let open = i + 1 + method.len();
            if method.is_empty() || b.get(open) != Some(&b'(') {
                return Err(format!("the schema continues with `{}`", squeeze(&expr[i..])));
            }
            let end = close(b, open).min(b.len());
            let args = expr[open + 1..end].trim();
            i = end + 1;
            let keys = || object_keys(args);
            match method {
                "extend" | "safeExtend" => merge(&mut fields, self.zod_object(file, args, depth)?),
                "merge" | "and" => merge(&mut fields, self.zod_shape(file, args, depth + 1)?),
                "partial" | "required" => {
                    let (to, only) = (method == "partial", keys());
                    for f in fields.iter_mut().filter(|f| only.is_empty() || only.contains(&f.name)) {
                        f.optional = Some(to);
                    }
                }
                "pick" => fields = keep(fields, &keys(), true),
                "omit" => fields = keep(fields, &keys(), false),
                m if ZOD_NEUTRAL.contains(&m) => {}
                m => return Err(format!("the schema is changed by `.{m}()`")),
            }
        }
    }

    /// `{ a: z.string(), b, ...other.shape }`, braces included.
    fn zod_object(&self, file: usize, literal: &str, depth: u8) -> Shape {
        let literal = literal.trim();
        if !literal.starts_with('{') {
            // `z.object(shape)`: the shape is a constant.
            if !literal.is_empty() && literal.chars().all(is_ident) {
                return self.zod_named(file, literal, depth + 1);
            }
            return Err(format!("the schema takes `{}`, not an object literal", squeeze(literal)));
        }
        let inner = &literal[1..close(literal.as_bytes(), 0).min(literal.len())];
        let mut fields = Vec::new();
        for part in split_top(inner, b',', false) {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some(spread) = part.strip_prefix("...") {
                let name = spread.trim().strip_suffix(".shape").unwrap_or(spread.trim());
                if name.is_empty() || !name.chars().all(is_ident) {
                    return Err(format!("the schema spreads `{}`", squeeze(spread)));
                }
                merge(&mut fields, self.zod_named(file, name, depth + 1)?);
                continue;
            }
            let Some((name, value)) = key_value(part) else {
                return Err(format!("the schema has a computed key `{}`", squeeze(part)));
            };
            merge(&mut fields, vec![zod_field(name, value)]);
        }
        Ok(fields)
    }

    /// The parameters of one route. `path` is the route as declared, `args` the handler's arguments.
    pub(crate) fn params(&self, file: usize, path: &str, args: &[Arg]) -> Params {
        let of = |names: &[&str]| args.iter().filter(|a| names.contains(&a.decorator.as_str())).collect::<Vec<_>>();
        let params = of(&["Param"]);
        // A `@Param() p: Dto` only adds types to the names the path already gives.
        let typed: Vec<Field> = params
            .iter()
            .filter(|a| a.key.is_none())
            .filter_map(|a| self.type_shape(file, a.ty.as_deref()?, 0).ok())
            .flatten()
            .collect();
        let path = path
            .split('/')
            .filter_map(|s| s.strip_prefix(':'))
            .map(|s| {
                let name = s.split(['(', '?']).next().unwrap_or(s);
                let named = params.iter().find(|a| a.key.as_deref() == Some(name)).and_then(|a| a.ty.clone());
                let ty = named.or_else(|| typed.iter().find(|f| f.name == name).and_then(|f| f.ty.clone()));
                Field { name: name.to_string(), ty, optional: Some(s.ends_with('?')) }
            })
            .collect();
        let named = |a: &&Arg| a.key.clone().map(|name| Field { name, ty: a.ty.clone(), optional: Some(a.optional) });
        Params {
            path,
            query: self.set(file, &of(&["Query"])),
            body: self.set(file, &of(&["Body"])),
            headers: of(&["Headers"]).iter().filter_map(named).collect(),
            upload: !of(&["UploadedFile", "UploadedFiles"]).is_empty(),
            raw_request: !of(&["Req", "Request"]).is_empty(),
        }
    }

    fn set(&self, file: usize, args: &[&Arg]) -> ParamSet {
        let mut out = ParamSet::default();
        let mut notes = Vec::new();
        for a in args {
            match (&a.key, &a.ty) {
                (Some(key), ty) => merge(
                    &mut out.fields,
                    vec![Field { name: key.clone(), ty: ty.clone(), optional: Some(a.optional) }],
                ),
                (None, None) => notes.push("the argument has no type".to_string()),
                (None, Some(ty)) => {
                    out.dto = Some(ty.clone());
                    match self.type_shape(file, ty, 0) {
                        Ok(fields) => merge(&mut out.fields, fields),
                        Err(why) => notes.push(why),
                    }
                }
            }
        }
        out.status = match (args.is_empty(), notes.is_empty(), out.fields.is_empty()) {
            (true, ..) => Known::None,
            (_, true, _) => Known::Known,
            (_, false, true) => Known::Unknown,
            (_, false, false) => Known::Partial,
        };
        out.note = (!notes.is_empty()).then(|| notes.join("; "));
        out
    }
}

/// Later fields replace earlier ones of the same name, in place.
fn merge(into: &mut Vec<Field>, more: Vec<Field>) {
    for f in more {
        match into.iter_mut().find(|x| x.name == f.name) {
            Some(slot) => *slot = f,
            None => into.push(f),
        }
    }
}

fn all_optional(mut fields: Vec<Field>) -> Vec<Field> {
    fields.iter_mut().for_each(|f| f.optional = Some(true));
    fields
}

fn keep(fields: Vec<Field>, keys: &[String], listed: bool) -> Vec<Field> {
    fields.into_iter().filter(|f| keys.contains(&f.name) == listed).collect()
}

/// `key: value` of an object literal; a shorthand `key` has an empty value.
fn key_value(part: &str) -> Option<(&str, &str)> {
    let b = part.as_bytes();
    let (name, after) = if matches!(b.first(), Some(b'\'' | b'"')) {
        let end = skip_str(b, 0);
        (part.get(1..end.checked_sub(1)?)?, end)
    } else {
        let name = ident_at(part, 0);
        (name, name.len())
    };
    let colon = skip_ws(b, after);
    match b.get(colon) {
        _ if name.is_empty() => None,
        None => Some((name, "")),
        Some(b':') => Some((name, part[colon + 1..].trim())),
        _ => None,
    }
}

fn object_keys(literal: &str) -> Vec<String> {
    let literal = literal.trim();
    if !literal.starts_with('{') {
        return Vec::new();
    }
    let inner = &literal[1..close(literal.as_bytes(), 0).min(literal.len())];
    split_top(inner, b',', false).iter().filter_map(|p| key_value(p.trim())).map(|(k, _)| k.to_string()).collect()
}

/// The methods called on the head of an expression: `x.a().b(1)` → `a`, `b`.
fn chain(expr: &str) -> Vec<&str> {
    let b = expr.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' | b'`' => i = skip_str(b, i),
            b'(' | b'[' | b'{' => i = close(b, i) + 1,
            b'.' => {
                let name = ident_at(expr, i + 1);
                out.push(name);
                i += 1 + name.len();
            }
            _ => i += 1,
        }
    }
    out
}

/// One field of a zod object. The kind is the first call after `z.`; a value that starts with a
/// name (a shared helper schema) keeps that name, and whether it is optional stays unknown.
fn zod_field(name: &str, value: &str) -> Field {
    let methods = chain(value);
    let left_out = methods.iter().any(|m| matches!(*m, "optional" | "nullish" | "default" | "catch"));
    let head = ident_at(value, 0);
    let (ty, optional) = if head == "z" {
        let kind = methods.iter().copied().find(|m| *m != "coerce").unwrap_or("");
        let args = value.find('(').map(|o| &value[o + 1..close(value.as_bytes(), o).min(value.len())]).unwrap_or("");
        let ty = match kind {
            "enum" | "literal" if !literals(args).is_empty() => format!("enum: {}", literals(args).join(" | ")),
            "enum" | "nativeEnum" if !args.trim().is_empty() && args.trim().chars().all(is_ident) => {
                format!("enum {}", args.trim())
            }
            "nativeEnum" => "enum".to_string(),
            "" => "?".to_string(),
            k => k.to_string(),
        };
        (Some(squeeze(&ty)), Some(left_out))
    } else if head.is_empty() {
        (None, None)
    } else {
        (Some(head.to_string()), left_out.then_some(true))
    };
    Field { name: name.to_string(), ty, optional }
}

/// The first `target` at or after `from` outside strings and brackets.
fn find_top(b: &[u8], from: usize, target: u8) -> Option<usize> {
    let mut i = from;
    while i < b.len() {
        match b[i] {
            c if c == target => return Some(i),
            b';' => return None,
            b'\'' | b'"' | b'`' => i = skip_str(b, i),
            b'(' | b'[' | b'{' => i = close(b, i) + 1,
            _ => i += 1,
        }
    }
    None
}

/// Where the expression starting at `from` ends: a `;`, or a line break the next line doesn't
/// continue with a `.`, an operator or a closing bracket.
fn expr_end(b: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < b.len() {
        match b[i] {
            b';' => return i,
            b'\'' | b'"' | b'`' => i = skip_str(b, i),
            b'(' | b'[' | b'{' => i = close(b, i) + 1,
            b')' | b']' | b'}' => return i,
            b'\n' => {
                let next = skip_ws(b, i);
                let before = b[from..i].iter().rev().find(|c| !c.is_ascii_whitespace()).copied();
                let open = matches!(before, None | Some(b'=' | b'|' | b'&' | b'<' | b',' | b':' | b'.'));
                if !open && !matches!(b.get(next), Some(b'.' | b'|' | b'&' | b'?' | b':' | b'>')) {
                    return i;
                }
                i = next.max(i + 1);
            }
            _ => i += 1,
        }
    }
    b.len()
}

/// The properties of a class, interface or type-literal body; methods are skipped.
fn members(body: &str) -> Vec<Field> {
    let b = body.as_bytes();
    let (mut out, mut i, mut decorated_optional) = (Vec::new(), 0, false);
    while i < b.len() {
        i = skip_ws(b, i);
        let Some(&c) = b.get(i) else { break };
        let name = match c {
            b'@' => {
                let dec = ident_at(body, i + 1);
                decorated_optional |= matches!(dec, "IsOptional" | "ApiPropertyOptional");
                i = skip_ws(b, i + 1 + dec.len());
                if b.get(i) == Some(&b'(') {
                    i = close(b, i) + 1;
                }
                continue;
            }
            b'\'' | b'"' => {
                let end = skip_str(b, i);
                let name = body.get(i + 1..end.saturating_sub(1)).unwrap_or("");
                i = end;
                name
            }
            // An index signature says nothing about named fields.
            b'[' => {
                i = member_end(b, close(b, i) + 1);
                continue;
            }
            c if is_ident(c as char) => {
                let word = ident_at(body, i);
                i += word.len();
                let next = b.get(skip_ws(b, i)).copied();
                if MODIFIERS.contains(&word) && next.is_some_and(|n| is_ident(n as char) || n == b'\'' || n == b'"') {
                    continue;
                }
                word
            }
            _ => {
                i += 1;
                continue;
            }
        };
        let mut j = skip_ws(b, i);
        let mut optional = std::mem::take(&mut decorated_optional);
        match b.get(j) {
            Some(b'?') => {
                optional = true;
                j = skip_ws(b, j + 1);
            }
            Some(b'!') => j = skip_ws(b, j + 1),
            _ => {}
        }
        match b.get(j) {
            Some(b'(' | b'<') => {
                // A method: its parameters, then a body or a `;`.
                let open = if b[j] == b'(' { j } else { find_top(b, j, b'(').unwrap_or(b.len()) };
                let after = close(b, open.min(b.len().saturating_sub(1))) + 1;
                i = match (find_top(b, after, b'{'), find_top(b, after, b';')) {
                    (Some(block), semi) if semi.is_none_or(|s| block < s) => close(b, block) + 1,
                    (_, Some(semi)) => semi + 1,
                    _ => b.len(),
                };
            }
            Some(b':') => {
                let end = member_end(b, j + 1);
                let ty = split_top(&body[j + 1..end.min(b.len())], b'=', true).first().map(|t| squeeze(t));
                out.push(Field { name: name.to_string(), ty: ty.filter(|t| !t.is_empty()), optional: Some(optional) });
                i = end;
            }
            other => {
                out.push(Field { name: name.to_string(), ty: None, optional: Some(optional) });
                i = if other == Some(&b'=') { member_end(b, j + 1) } else { j };
            }
        }
    }
    out
}

/// Where a property ends: `;`, a top-level `,`, or a line break the type doesn't continue over.
fn member_end(b: &[u8], from: usize) -> usize {
    let (mut i, mut angles) = (from, 0i32);
    while i < b.len() {
        match b[i] {
            b';' => return i,
            b',' if angles == 0 => return i,
            b'<' => angles += 1,
            b'>' if angles > 0 && b[i - 1] != b'=' => angles -= 1,
            b'\'' | b'"' | b'`' => {
                i = skip_str(b, i);
                continue;
            }
            b'(' | b'[' | b'{' => {
                i = close(b, i) + 1;
                continue;
            }
            b'\n' if angles == 0 => {
                let before = b[from..i].iter().rev().find(|c| !c.is_ascii_whitespace()).copied();
                let next = b.get(skip_ws(b, i)).copied();
                if !matches!(before, None | Some(b'|' | b'&' | b'=' | b':')) && !matches!(next, Some(b'|' | b'&')) {
                    return i;
                }
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

/// The module `name` is imported from in this file, with the name it has there.
fn import_of(code: &str, name: &str) -> Option<(String, String)> {
    let b = code.as_bytes();
    for i in keyword_at(code, "import") {
        let rest = &code[i..];
        let Some(open) = rest.find('{') else { continue };
        // `import x from 'y'` has its string before any brace.
        if rest[..open].contains(['\'', '"', ';']) {
            continue;
        }
        let end = close(b, i + open).min(b.len());
        let clause = &code[i + open + 1..end];
        let original = clause.split(',').find_map(|part| {
            let words: Vec<&str> = part.split_whitespace().filter(|w| *w != "type").collect();
            match words.as_slice() {
                [n] if *n == name => Some(n.to_string()),
                [n, "as", alias] if *alias == name => Some(n.to_string()),
                _ => None,
            }
        });
        let Some(original) = original else { continue };
        let tail = code[end..].trim_start_matches('}').trim_start();
        let spec = literals(tail.strip_prefix("from")?.lines().next()?).into_iter().next()?;
        return Some((spec, original));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deadcode::strip_comments;

    fn files(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter().map(|(p, c)| (p.to_string(), strip_comments(c))).collect()
    }

    /// The parameters of the handler `name` in the first file, whose route path is `path`.
    fn params(list: &[(&str, &str)], name: &str, path: &str) -> Params {
        let files = files(list);
        let code = &files[0].1;
        let at = code.find(&format!("{name}(")).expect("handler") + name.len();
        Dtos::new(&files).params(0, path, &handler_args(code, at))
    }

    fn field(name: &str, ty: &str, optional: bool) -> Field {
        Field { name: name.into(), ty: Some(ty.into()), optional: Some(optional) }
    }

    #[test]
    fn named_decorators_give_path_query_and_header_fields() {
        let p = params(
            &[(
                "a.controller.ts",
                r#"@Controller("x") class A {
  @Get(":id/items/:itemId?")
  list(
    @Req() req: Request,
    @Param("id", ParseIntPipe) id: number,
    @Query("page") page?: string,
    @Query("tags") tags: Record<string, string[]> = {},
    @Headers("x-signature") sig: string,
    plain: string,
  ) {}
}"#,
            )],
            "list",
            "x/:id/items/:itemId?",
        );
        assert_eq!(
            p.path,
            vec![field("id", "number", false), Field { name: "itemId".into(), ty: None, optional: Some(true) }]
        );
        assert_eq!(p.query.status, Known::Known);
        assert_eq!(
            p.query.fields,
            vec![field("page", "string", true), field("tags", "Record<string, string[]>", false)]
        );
        assert_eq!(p.headers, vec![field("x-signature", "string", false)]);
        assert_eq!(p.body.status, Known::None);
        assert!(p.raw_request && !p.upload);
    }

    #[test]
    fn class_dtos_with_inheritance_and_mapped_types() {
        let list = [
            (
                "src/a.controller.ts",
                r#"import { CreateDto, UpdateDto as Upd } from "./dto/a.dto";
@Controller() class A {
  @Post() create(@Body() body: CreateDto) {}
  @Patch() update(@Body() body: Upd, @UploadedFile() file: Express.Multer.File) {}
  @Put() replace(@Body() body: PickedDto) {}
  @Post("inline") inline(@Body() body: { status: Status; note?: string }) {}
}"#,
            ),
            (
                "src/dto/a.dto.ts",
                r#"class Base { @IsUUID() id: string; }
export class CreateDto extends Base {
  @IsString()
  @MaxLength(10)
  name: string;

  @IsOptional() @IsInt() age: number;
  tags?: string[] = [];
  private secret(): string { return "x"; }
  get upper() { return this.name; }
}
export class UpdateDto extends PartialType(CreateDto) {}
export class PickedDto extends OmitType(CreateDto, ["age", "tags"] as const) { extra!: boolean }
"#,
            ),
        ];
        let create = params(&list, "create", "");
        assert_eq!(create.body.status, Known::Known);
        assert_eq!(create.body.dto.as_deref(), Some("CreateDto"));
        assert_eq!(
            create.body.fields,
            vec![
                field("id", "string", false),
                field("name", "string", false),
                field("age", "number", true),
                field("tags", "string[]", true)
            ]
        );
        let update = params(&list, "update", "");
        assert!(update.body.fields.iter().all(|f| f.optional == Some(true)));
        assert_eq!(update.body.fields.len(), 4);
        assert!(update.upload);
        let replace = params(&list, "replace", "");
        let names: Vec<&str> = replace.body.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["id", "name", "extra"]);
        let inline = params(&list, "inline", "");
        assert_eq!(inline.body.fields, vec![field("status", "Status", false), field("note", "string", true)]);
    }

    #[test]
    fn zod_dtos_follow_named_schemas_and_their_chains() {
        let list = [
            (
                "src/fee.controller.ts",
                r#"import { CreateFeeBodyDto, FeeIdParamsDto, ListQueryDto, PatchDto } from "@/modules/fee/dto/fee.dto";
@Controller("fees") class Fees {
  @Post() create(@Body() body: CreateFeeBodyDto) {}
  @Get() list(@Query() query: ListQueryDto) {}
  @Patch(":id") update(@Param() params: FeeIdParamsDto, @Body() body: PatchDto) {}
}"#,
            ),
            (
                "src/modules/fee/dto/fee.dto.ts",
                r#"import { numericString } from "@/common/zod-helpers";
import { pageSchema } from "./page";
const idParamsSchema = z.object({ id: numericString });
export class FeeIdParamsDto extends createZodDto(idParamsSchema) {}
const createFeeSchema = z
  .object({
    scope: z.nativeEnum(FeeScope),
    kind: z.enum(["flat", "percent"]),
    userId: numericString.optional(),
    amount: z.coerce.number().min(0),
    enabled: z.boolean().default(true),
    "x-note": z.string().nullish(),
  })
  .strict()
  .refine((v) => v.amount > 0, { message: "no" });
export class CreateFeeBodyDto extends createZodDto(createFeeSchema) {}
export class PatchDto extends createZodDto(createFeeSchema.omit({ scope: true, kind: true }).partial()) {}
export class ListQueryDto extends createZodDto(
  pageSchema.extend({ q: z.string().optional() }),
) {}
"#,
            ),
            ("src/modules/fee/dto/page.ts", "export const pageSchema = z.object({ page: z.coerce.number(), ...sortSchema.shape })\nexport const sortSchema = z.object({ sort: z.string().optional() })"),
            // Another file's `idParamsSchema` must not be picked over the DTO's own.
            ("src/modules/other/other.dto.ts", "const idParamsSchema = z.object({ otherId: z.string() })"),
        ];
        let create = params(&list, "create", "fees");
        assert_eq!(create.body.status, Known::Known, "{:?}", create.body.note);
        assert_eq!(
            create.body.fields,
            vec![
                field("scope", "enum FeeScope", false),
                field("kind", "enum: flat | percent", false),
                field("userId", "numericString", true),
                field("amount", "number", false),
                field("enabled", "boolean", true),
                field("x-note", "string", true),
            ]
        );
        let list_q = params(&list, "list", "fees");
        assert_eq!(
            list_q.query.fields,
            vec![field("page", "number", false), field("sort", "string", true), field("q", "string", true)]
        );
        let update = params(&list, "update", "fees/:id");
        // The helper's own optionality is not visible from here.
        assert_eq!(update.path, vec![field("id", "numericString", false)]);
        let names: Vec<&str> = update.body.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["userId", "amount", "enabled", "x-note"]);
        assert!(update.body.fields.iter().all(|f| f.optional == Some(true)));
    }

    #[test]
    fn unreadable_shapes_are_unknown_with_a_reason_never_guessed() {
        let list = [
            (
                "a.controller.ts",
                r#"@Controller() class A {
  @Post("a") any(@Body() body: any) {}
  @Post("b") union(@Body() body: UnionDto) {}
  @Post("c") twice(@Body() body: TwiceDto) {}
  @Post("d") missing(@Body() body: ElsewhereDto) {}
  @Post("e") mixed(@Query("a") a: string, @Query() rest: Record<string, string>) {}
  @Post("f") built(@Body() body: BuiltDto) {}
  @Post("g") untyped(@Body() body) {}
}
export class UnionDto extends createZodDto(z.discriminatedUnion("kind", [a, b])) {}
export class BuiltDto extends createZodDto(makeSchema({ strict: true })) {}"#,
            ),
            ("x/one.ts", "export class TwiceDto { a: string }"),
            ("y/two.ts", "export class TwiceDto { b: string }"),
        ];
        let body = |name: &str| params(&list, name, "").body;
        for name in ["any", "union", "twice", "missing", "built", "untyped"] {
            let b = body(name);
            assert_eq!(b.status, Known::Unknown, "{name}");
            assert!(b.fields.is_empty(), "{name}");
            assert!(b.note.is_some(), "{name}");
        }
        assert!(body("any").note.unwrap().contains("typed `any`"));
        assert!(body("twice").note.unwrap().contains("2 declarations"));
        assert!(body("missing").note.unwrap().contains("not declared"));
        let mixed = params(&list, "mixed", "").query;
        assert_eq!(mixed.status, Known::Partial);
        assert_eq!(mixed.fields, vec![field("a", "string", false)]);
    }

    #[test]
    fn interfaces_type_aliases_and_inferred_schemas() {
        let list = [(
            "a.controller.ts",
            r#"@Controller() class A {
  @Post("a") a(@Body() body: Payload) {}
  @Post("b") b(@Body() body: Inferred) {}
  @Post("c") c(@Body() body: Alias) {}
}
interface Named { name: string }
interface Payload extends Named {
  items: Array<{ id: string, qty: number }>
  note?: string
  [key: string]: unknown
}
const shape = { code: z.string().length(6) }
const schema = z.object(shape)
type Inferred = z.infer<
  typeof schema
>
type Alias = Partial<Named>"#,
        )];
        assert_eq!(
            params(&list, "a", "").body.fields,
            vec![
                field("name", "string", false),
                field("items", "Array<{ id: string, qty: number }>", false),
                field("note", "string", true)
            ]
        );
        assert_eq!(params(&list, "b", "").body.fields, vec![field("code", "string", false)]);
        assert_eq!(params(&list, "c", "").body.fields, vec![field("name", "string", true)]);
    }
}
