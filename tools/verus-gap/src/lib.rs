//! Finds Verus contracts that leave the result of a function open.
//!
//! For each executable function the tool writes a proof function that takes two
//! outcomes, assumes that both satisfy the contract for the same input, and asks
//! Verus to show that they are equal. Verus answers per compared part (the
//! result, each field of it, each field of a `&mut` argument afterwards).
//!
//! Without `&mut` arguments the question names the function, and Verus uses the contract as it
//! understands it (`call_ensures`). Verus has no such form for `&mut` arguments, so there the
//! clauses are copied, but only if every part of them is on the list in `plain.rs`.
//!
//! It cannot see a contract that allows one outcome, but the wrong one, or a function that returns
//! nothing and changes nothing through its arguments.

use proc_macro2::{Delimiter, Spacing, TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use verus_syn::spanned::Spanned;
use verus_syn::punctuated::Punctuated;
use verus_syn::{
    Attribute, Fields, FnArgKind, FnMode, GenericParam, ImplItem, Item, Meta, Pat, ReturnType, Signature, TraitItem,
    Token, Type, UseTree, Visibility,
};

mod plain;

/// Name of the module the questions are written into.
pub const GAP_MODULE: &str = "verus_gap";
const EXCEPTION: &str = "verus-gap: open because";

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    /// Verus has not answered yet, or gave no answer.
    Unasked,
    /// Verus showed that any two outcomes the question compares are equal.
    NoSecond,
    /// The named parts are not fixed by the contract.
    Open(Vec<String>),
    /// No input and output satisfy the contract together.
    Contradictory,
    /// The solver gave up; this says nothing about the contract.
    NotFinished,
    /// The tool could not put the question.
    CouldNotAsk(String),
    /// Returns nothing and changes nothing through its arguments.
    OutOfReach,
}

/// What Verus answered, by function.
#[derive(Default)]
pub struct Answers {
    /// Compared parts that Verus could not show to be equal.
    pub open: BTreeMap<usize, BTreeSet<usize>>,
    /// Equality questions Verus rejected.
    pub not_same: HashSet<usize>,
    /// Functions whose contract can hold.
    pub possible: HashSet<usize>,
    pub slow: HashSet<usize>,
    pub slow_possible: HashSet<usize>,
}

impl Answers {
    pub fn verdict(&self, i: usize, label: impl Fn(usize) -> String) -> Verdict {
        if let Some(parts) = self.open.get(&i) {
            Verdict::Open(parts.iter().map(|&k| label(k)).collect())
        } else if self.not_same.contains(&i) {
            Verdict::Open(vec!["unknown part".into()])
        } else if self.slow.contains(&i) || self.slow_possible.contains(&i) {
            Verdict::NotFinished
        } else if !self.possible.contains(&i) {
            Verdict::Contradictory
        } else {
            Verdict::NoSecond
        }
    }
}

#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    pub file: PathBuf,
    pub line: usize,
    /// `external_body`: Verus believes the contract without checking the body.
    pub trusted: bool,
    pub has_ensures: bool,
    /// Reason written above the function with `// verus-gap: open because ...`.
    pub exception: Option<String>,
    pub verdict: Verdict,
    question: Option<Question>,
    module: usize,
    /// Module, implementation and name: what makes a function a different one.
    identity: String,
    /// Checks (index into `Crate::checks`) this question relies on.
    relies_on: BTreeSet<usize>,
}

#[derive(Debug, Clone)]
struct Question {
    impl_header: Option<String>,
    generics: String,
    where_clause: String,
    params: Vec<String>,
    requires: Vec<String>,
    /// The contract for the first and for the second outcome.
    outcome: [Vec<String>; 2],
    /// Label and equality for each compared part.
    parts: Vec<(String, String)>,
}

/// One place in a source file where a question module can be inserted.
#[derive(Debug, Clone)]
struct Module {
    file: PathBuf,
    /// Module path inside the crate, for example `engine::inner`.
    path: Vec<String>,
    insert_at: usize,
    /// The module, or one around it, depends on a `cfg` the tool cannot decide.
    unsure: bool,
}

#[derive(Debug, Clone)]
struct StructInfo {
    fields: Option<Vec<(String, Type, bool)>>,
    module: Vec<String>,
    parameters: Parameters,
    const_at: Vec<bool>,
    /// Types of all fields and defaults of parameters, also of the variants of an enum and of a type Verus takes on trust.
    inside: Vec<Type>,
    /// A proof function that compiles only if `fields` are all fields.
    complete: String,
}

/// `type` names: what they stand for.
#[derive(Debug, Clone)]
struct Alias {
    to: Type,
    module: Vec<String>,
    parameters: Parameters,
    const_at: Vec<bool>,
    defaults: Vec<Type>,
}

/// Something the tool read from the source text and the compiler has to confirm.
/// Imports and macros can give a name another meaning than the text suggests.
#[derive(Debug, Clone, PartialEq)]
struct Check {
    module: Vec<String>,
    code: String,
    doubt: String,
}

/// What a type is made of, as far as the source text shows it.
#[derive(Default)]
struct Walk {
    /// Behind a `&`, where nothing can change.
    shared: bool,
    seen: HashSet<(String, bool)>,
    checks: Vec<Check>,
    has_mut: bool,
    has_pointer: bool,
    /// A type whose inside the text does not show.
    unknown: Option<String>,
}

/// Path, file and `verus!` items of a module, and where its questions go.
struct Parsed {
    path: Vec<String>,
    file: PathBuf,
    items: Vec<Item>,
    insert_at: usize,
    unsure: bool,
}

/// A place with a contract, or perhaps one, that gets no verdict.
#[derive(Debug, Clone)]
pub struct LeftOut {
    pub file: PathBuf,
    pub line: usize,
    pub what: String,
}

#[derive(Default)]
pub struct Crate {
    pub functions: Vec<Function>,
    /// Contracts this tool does not look at.
    pub left_out: Vec<LeftOut>,
    modules: Vec<Module>,
    sources: BTreeMap<PathBuf, String>,
    types: HashMap<String, StructInfo>,
    aliases: HashMap<String, Alias>,
    /// Trait functions with an ensures clause.
    trait_ensures: HashSet<(String, String)>,
    checks: Vec<Check>,
    parsed: Vec<Parsed>,
    names: Names,
}

/// Which names can mean more than one thing. Types and traits are looked up by their bare name,
/// so such a name must not lead to the fields or the contract of the wrong one.
#[derive(Default)]
struct Names {
    /// How often this crate declares a type or trait of this name.
    declared: HashMap<String, usize>,
    /// `use` with a path: its first segment, and the name it brings in.
    imported: Vec<(String, String)>,
    /// Names of imports under another name, and of generic parameters.
    other: HashSet<String>,
    modules: HashSet<String>,
}

/// Types of the standard libraries and of vstd that the tool knows, and where they live.
const STD_TYPES: [(&str, &str); 12] = [
    ("Option", "core::option::Option"),
    ("Result", "core::result::Result"),
    ("Ordering", "core::cmp::Ordering"),
    ("PhantomData", "core::marker::PhantomData"),
    ("Vec", "gap_alloc::vec::Vec"),
    ("String", "gap_alloc::string::String"),
    ("Box", "gap_alloc::boxed::Box"),
    ("Ghost", "vstd::prelude::Ghost"),
    ("Seq", "vstd::prelude::Seq"),
    ("Set", "vstd::prelude::Set"),
    ("Map", "vstd::prelude::Map"),
    ("str", ""),
];

/// Types without anything inside.
const PLAIN: [&str; 18] = [
    "bool", "char", "f32", "f64", "i8", "i16", "i32", "i64", "i128", "int", "isize", "nat", "u8", "u16", "u32", "u64", "u128", "usize",
];

fn plain_path(name: &str) -> String {
    let home = if matches!(name, "int" | "nat") { "vstd::prelude" } else { "core::primitive" };
    format!("{home}::{name}")
}

fn is_std(name: &str) -> bool {
    STD_TYPES.iter().any(|s| s.0 == name)
}

impl Names {
    fn note(&mut self, item: &Item) {
        let (attrs, name, generics) = match item {
            Item::Struct(x) => (&x.attrs, Some(&x.ident), Some(&x.generics)),
            Item::Enum(x) => (&x.attrs, Some(&x.ident), Some(&x.generics)),
            Item::Union(x) => (&x.attrs, Some(&x.ident), Some(&x.generics)),
            Item::Type(x) => (&x.attrs, Some(&x.ident), Some(&x.generics)),
            Item::Trait(x) => (&x.attrs, Some(&x.ident), Some(&x.generics)),
            Item::Fn(x) => (&x.attrs, None, Some(&x.sig.generics)),
            Item::Impl(x) => (&x.attrs, None, Some(&x.generics)),
            Item::Use(x) => (&x.attrs, None, None),
            _ => return,
        };
        if compiled_out(attrs) {
            return;
        }
        if let Some(n) = name {
            *self.declared.entry(n.to_string()).or_default() += 1;
        }
        self.generics(generics);
        match item {
            Item::Use(u) => self.import(None, &u.tree),
            Item::Impl(i) => i.items.iter().for_each(|x| if let ImplItem::Fn(f) = x { self.generics(Some(&f.sig.generics)) }),
            _ => {}
        }
    }

    fn generics(&mut self, g: Option<&verus_syn::Generics>) {
        self.other.extend(g.into_iter().flat_map(|g| g.type_params()).map(|t| t.ident.to_string()));
    }

    fn import(&mut self, first: Option<&str>, tree: &UseTree) {
        match tree {
            UseTree::Path(p) => {
                let here = p.ident.to_string();
                self.import(Some(first.unwrap_or(&here)), &p.tree);
            }
            UseTree::Name(n) => self.imported.extend(first.map(|f| (f.to_string(), n.ident.to_string()))),
            UseTree::Rename(n) => {
                self.other.insert(n.rename.to_string());
            }
            UseTree::Group(g) => g.items.iter().for_each(|t| self.import(first, t)),
            UseTree::Glob(_) => {}
        }
    }

    fn local(&self, segment: &str) -> bool {
        matches!(segment, "crate" | "self" | "super") || self.modules.contains(segment)
    }

    fn ambiguous(&self, name: &str) -> bool {
        let std = is_std(name);
        let declared = self.declared.get(name).copied().unwrap_or(0);
        declared > usize::from(!std)
            || self.other.contains(name)
            || self.imported.iter().any(|(first, n)| {
                n == name && !self.local(first) && !(std && matches!(first.as_str(), "std" | "core" | "alloc" | "vstd"))
            })
    }

    /// Where a trait of `HARMLESS` lives, if the name can mean no other.
    fn harmless(&self, name: &str) -> Option<&'static str> {
        let known = !self.declared.contains_key(name)
            && !self.other.contains(name)
            && self.imported.iter().all(|(first, n)| n != name || (matches!(first.as_str(), "std" | "core" | "alloc" | "vstd") && !self.modules.contains(first)));
        HARMLESS.iter().find(|h| known && h.0 == name).map(|h| h.1)
    }

    /// The name of a type, if it can only mean one.
    fn of(&self, ty: &Type) -> Option<String> {
        let name = last_ident(ty)?;
        if let Type::Path(p) = ty {
            let n = p.path.segments.len() - 1;
            let mut before = p.path.segments.iter().take(n).map(|s| s.ident.to_string());
            let std = before.clone().next().is_some_and(|f| matches!(f.as_str(), "std" | "core" | "alloc") && !self.modules.contains(&f));
            if is_std(&name) && n > 0 && !std {
                return None;
            }
            if p.qself.is_some() || !((std && is_std(&name)) || before.all(|s| self.local(&s))) {
                return None;
            }
        }
        (!self.ambiguous(&name)).then_some(name)
    }
}

/// Where a line of the generated source came from.
#[derive(Debug, Clone, PartialEq)]
pub enum Origin {
    /// Any line of the equality question of this function.
    Question(usize),
    /// The line that compares this part.
    Part(usize, usize),
    /// The question whether the contract can hold at all.
    Possible(usize),
    /// A check that several questions rely on.
    Check(usize),
}

/// A generated line, and what it stands for if Verus names it in an error.
type Line = (String, Option<Origin>);

pub struct Generated {
    /// File text by path relative to the source root.
    pub files: BTreeMap<PathBuf, String>,
    pub origins: HashMap<(PathBuf, usize), Origin>,
    /// Verus module names that hold questions.
    pub modules: Vec<String>,
    /// Number of proof functions written.
    pub proofs: usize,
}

/// The clauses as the parser understood them, if that is what the source says. The parser adds
/// parentheses (`a ==> b ==> c`), so the text is compared without them, token by token.
fn as_written(src: &str, node: &impl ToTokens) -> Result<String, String> {
    fn leaves(ts: TokenStream, out: &mut Vec<String>, at: &mut Vec<std::ops::Range<usize>>) {
        for t in ts {
            match t {
                TokenTree::Group(g) => {
                    at.extend([g.span_open().byte_range(), g.span_close().byte_range()]);
                    let (a, b) = match g.delimiter() {
                        Delimiter::Brace => ("{", "}"),
                        Delimiter::Bracket => ("[", "]"),
                        Delimiter::Parenthesis | Delimiter::None => ("", ""),
                    };
                    out.push(a.into());
                    leaves(g.stream(), out, at);
                    out.push(b.into());
                }
                t => {
                    at.push(t.span().byte_range());
                    out.push(t.to_string());
                }
            }
        }
        out.retain(|x| !x.is_empty());
    }
    let ts = node.to_token_stream();
    let (mut parsed, mut written, mut at) = (vec![], vec![], vec![]);
    leaves(ts.clone(), &mut parsed, &mut at);
    at.retain(|x| !x.is_empty());
    let whole = at.iter().map(|x| x.start).min().unwrap_or(0)..at.iter().map(|x| x.end).max().unwrap_or(0);
    if let Some(Ok(w)) = src.get(whole).map(str::parse::<TokenStream>) {
        leaves(w, &mut written, &mut vec![]);
    }
    if parsed != written {
        return Err("a contract the tool cannot read back".into());
    }
    if parsed.iter().any(|x| x.contains('\n')) {
        return Err("a line break inside a text in the contract".into());
    }
    Ok(ts.to_string())
}

fn has_attr(attrs: &[Attribute], word: &str) -> bool {
    attrs.iter().filter(|a| !a.path().is_ident("doc")).any(|a| {
        a.to_token_stream().into_iter().any(|t| match t {
            TokenTree::Group(g) => g.stream().to_string().replace(' ', "").contains(word),
            _ => false,
        })
    })
}

/// Verus runs without features, tests or Kani. `None`: this depends on the machine.
fn holds(cfg: &Meta) -> Option<bool> {
    match cfg {
        Meta::Path(p) if p.is_ident("test") || p.is_ident("kani") => Some(false),
        Meta::Path(p) if p.is_ident("verus_keep_ghost") => Some(true),
        Meta::NameValue(v) if v.path.is_ident("feature") => Some(false),
        Meta::List(l) => {
            let parts = l.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated).ok()?;
            let parts: Vec<Option<bool>> = parts.iter().map(holds).collect();
            let decides = |v: bool| if parts.contains(&Some(v)) { Some(v) } else if parts.contains(&None) { None } else { Some(!v) };
            match last_name(&l.path).as_str() {
                "not" => parts.first().copied().flatten().map(|v| !v),
                "all" => decides(false),
                "any" => decides(true),
                _ => None,
            }
        }
        _ => None,
    }
}

fn compiled_out(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| a.path().is_ident("cfg") && a.parse_args::<Meta>().is_ok_and(|m| holds(&m) == Some(false)))
}

/// Whether the item exists depends on the machine or on something this tool does not know.
fn may_be_missing(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        if a.path().is_ident("cfg") {
            return !a.parse_args::<Meta>().is_ok_and(|m| holds(&m).is_some());
        }
        a.path().is_ident("cfg_attr") && a.meta.to_token_stream().into_iter().any(|t| matches!(t, TokenTree::Group(g) if words(&g.stream().to_string()).contains("cfg")))
    })
}

/// Every name in a piece of code.
fn words(code: &str) -> HashSet<String> {
    code.split(|c: char| !c.is_alphanumeric() && c != '_').map(String::from).collect()
}

fn external(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        let s = a.to_token_stream().to_string().replace(' ', "");
        s == "#[verifier::external]" || s == "#[verifier(external)]"
    })
}

/// `#[verus_spec(...)]` and the like.
fn in_attribute(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| last_name(a.path()).starts_with("verus_"))
}

/// Type and const parameters, and whether their bounds let a function change nothing.
type Parameters = HashMap<String, bool>;

/// Traits of the standard libraries and of vstd through which a function can change nothing.
const HARMLESS: [(&str, &str); 13] = [
    ("Copy", "core::marker::Copy"),
    ("Clone", "core::clone::Clone"),
    ("Sized", "core::marker::Sized"),
    ("Send", "core::marker::Send"),
    ("Sync", "core::marker::Sync"),
    ("PartialEq", "core::cmp::PartialEq"),
    ("Eq", "core::cmp::Eq"),
    ("PartialOrd", "core::cmp::PartialOrd"),
    ("Ord", "core::cmp::Ord"),
    ("Debug", "core::fmt::Debug"),
    ("Structural", "vstd::prelude::Structural"),
    ("View", "vstd::prelude::View"),
    ("DeepView", "vstd::prelude::DeepView"),
];

/// The parameters of a function and its implementation. Anything can stand for them, also a
/// `&mut` or a pointer, so one bound with another trait, wherever it stands, may let the function
/// change what is behind any of them. The checks confirm the names of the traits.
fn from_outside(all: &[&verus_syn::Generics], names: &Names, here: &[String]) -> (Parameters, Vec<Check>) {
    let mut bounds = vec![];
    for g in all {
        g.type_params().for_each(|t| bounds.extend(&t.bounds));
        for p in g.where_clause.iter().flat_map(|w| &w.predicates) {
            if let verus_syn::WherePredicate::Type(p) = p {
                bounds.extend(&p.bounds);
            }
        }
    }
    let mut checks = vec![];
    let harmless = bounds.iter().all(|b| match b {
        verus_syn::TypeParamBound::Trait(t) => {
            let known = t.path.get_ident().and_then(|n| names.harmless(&n.to_string()));
            checks.extend(known.map(|target| name_check(here, &t.path, target)));
            known.is_some()
        }
        verus_syn::TypeParamBound::Lifetime(_) => true,
        _ => false,
    });
    let mut out = Parameters::new();
    for g in all {
        out.extend(parameters(g).map(|n| (n, harmless)));
        out.extend(g.const_params().map(|c| (c.ident.to_string(), true)));
    }
    (out, checks)
}

/// The types that stand for parameters nobody names.
fn defaults(g: &verus_syn::Generics) -> impl Iterator<Item = Type> + '_ {
    g.type_params().filter_map(|t| t.default.clone())
}

/// For each parameter that is not a lifetime: is it a constant?
fn const_at(g: &verus_syn::Generics) -> Vec<bool> {
    g.params.iter().filter(|p| !matches!(p, GenericParam::Lifetime(_))).map(|p| matches!(p, GenericParam::Const(_))).collect()
}

/// The parameters of a type: what stands for them is looked at where the type is used.
fn looked_at(g: &verus_syn::Generics) -> Parameters {
    parameters(g).map(|n| (n, true)).collect()
}

/// Names of the type and const parameters.
fn parameters(g: &verus_syn::Generics) -> impl Iterator<Item = String> + '_ {
    g.params.iter().filter_map(|p| match p {
        GenericParam::Type(t) => Some(t.ident.to_string()),
        GenericParam::Const(c) => Some(c.ident.to_string()),
        GenericParam::Lifetime(_) => None,
    })
}

/// The text as the parser counts it: without a byte order mark, and with a blank instead of a `#!` line.
fn readable(src: String) -> String {
    let src = src.strip_prefix('\u{feff}').unwrap_or(&src);
    if src.starts_with("#!") && !src[2..].trim_start().starts_with('[') {
        let end = src.find('\n').unwrap_or(src.len());
        return " ".repeat(end) + &src[end..];
    }
    src.to_string()
}

fn last_ident(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
        Type::Paren(p) => last_ident(&p.elem),
        Type::Group(g) => last_ident(&g.elem),
        _ => None,
    }
}

fn type_args(ty: &Type) -> Vec<Type> {
    given_args(ty).into_iter().flatten().collect()
}

/// The arguments of a type without lifetimes; `None` for one that cannot be a type.
fn given_args(ty: &Type) -> Vec<Option<Type>> {
    let Type::Path(p) = ty else { return vec![] };
    let Some(seg) = p.path.segments.last() else { return vec![] };
    let verus_syn::PathArguments::AngleBracketed(a) = &seg.arguments else { return vec![] };
    a.args
        .iter()
        .filter(|x| !matches!(x, verus_syn::GenericArgument::Lifetime(_)))
        .map(|x| match x {
            verus_syn::GenericArgument::Type(t) => Some(t.clone()),
            _ => None,
        })
        .collect()
}

/// `super::` and `self::` as seen from one module below.
fn below(code: &str) -> Result<String, String> {
    rename(code, &HashMap::new(), &HashMap::new())
}

/// Replaces names in a clause: `old(x)` by `pre[x]`, a bare `x` by `now[x]`.
/// Field names, path segments and struct-literal labels keep their name.
/// A new name that starts with `&` stands for a `&mut` argument: `x@`, `x.f()`, `x[i]` and `x->f`
/// become `(*x)@` and so on. All of them call a method, and a `&T` in place of
/// the `&mut T` can reach another one.
fn rename(clause: &str, pre: &HashMap<String, String>, now: &HashMap<String, String>) -> Result<String, String> {
    let ts: TokenStream = clause.parse().map_err(|e| format!("clause not readable: {e}"))?;
    let mut out = String::new();
    rename_stream(ts, pre, now, false, &mut out);
    Ok(out.trim().to_string())
}

fn rename_stream(ts: TokenStream, pre: &HashMap<String, String>, now: &HashMap<String, String>, literal: bool, out: &mut String) {
    let toks: Vec<TokenTree> = ts.into_iter().collect();
    let punct = |i: Option<usize>, c: char| {
        i.and_then(|i| toks.get(i)).is_some_and(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == c))
    };
    let index = |i: usize| matches!(toks.get(i), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Bracket);
    let place = |n: &str, next: usize| match n.strip_prefix('&') {
        Some(n) if punct(Some(next), '@') || punct(Some(next), '.') || punct(Some(next), '-') || index(next) => format!("(*{n})"),
        Some(n) => n.to_string(),
        None => n.to_string(),
    };
    let mut binder = false; // between the bars of `forall|i: int, j: int|`
    let mut awaiting = false; // after `forall`, before its first bar
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            TokenTree::Ident(id) => {
                let name = id.to_string();
                if matches!(name.as_str(), "forall" | "exists" | "choose") {
                    awaiting = true;
                }
                if name == "old" {
                    if let Some(TokenTree::Group(g)) = toks.get(i + 1) {
                        if let Some(p) = pre.get(&g.stream().to_string()) {
                            out.push_str(&place(p, i + 2));
                            out.push(' ');
                            i += 2;
                            continue;
                        }
                    }
                }
                let before = i.checked_sub(1);
                let before2 = i.checked_sub(2);
                let field = punct(before, '.') && !punct(before2, '.');
                let path = (punct(before, ':') && punct(before2, ':'))
                    || (punct(Some(i + 1), ':') && punct(Some(i + 2), ':'));
                // Between the bars of a closure `x: T` is a binder, elsewhere in a literal a label.
                let bars = toks[..i].iter().filter(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == '|')).count();
                let label = literal
                    && !binder
                    && bars % 2 == 0
                    && (i == 0 || punct(before, ','))
                    && punct(Some(i + 1), ':')
                    && !punct(Some(i + 2), ':');
                // The questions stand one module below the clause.
                let one_up = match name.as_str() {
                    "super" if !(punct(before, ':') && punct(before2, ':')) => Some("super :: super"),
                    "self" if path => Some("super"),
                    _ => None,
                };
                // `C { x, .. }` is short for `C { x: x, .. }`; the field keeps its name.
                let short = literal
                    && (i == 0 || punct(before, ','))
                    && (i + 1 == toks.len() || punct(Some(i + 1), ','));
                match now.get(&name) {
                    _ if one_up.is_some() => out.push_str(one_up.unwrap()),
                    Some(n) if short => out.push_str(&format!("{name}: {}", place(n, i + 1))),
                    Some(n) if !field && !path && !label => out.push_str(&place(n, i + 1)),
                    _ => out.push_str(&name),
                }
                out.push(' ');
            }
            TokenTree::Punct(p) => {
                if p.as_char() == '|' {
                    if awaiting {
                        awaiting = false;
                        binder = true;
                    } else if binder {
                        binder = false;
                    }
                }
                out.push(p.as_char());
                if p.spacing() == Spacing::Alone {
                    out.push(' ');
                }
            }
            TokenTree::Literal(l) => {
                out.push_str(&l.to_string());
                out.push(' ');
            }
            TokenTree::Group(g) => {
                let (a, b) = match g.delimiter() {
                    Delimiter::Parenthesis => ("(", ")"),
                    Delimiter::Brace => ("{ ", "}"),
                    Delimiter::Bracket => ("[", "]"),
                    Delimiter::None => ("", ""),
                };
                out.push_str(a);
                let literal = g.delimiter() == Delimiter::Brace
                    && i > 0
                    && matches!(&toks[i - 1], TokenTree::Ident(t) if t.to_string().starts_with(char::is_uppercase));
                rename_stream(g.stream(), pre, now, literal, out);
                out.push_str(b);
                out.push(' ');
            }
        }
        i += 1;
    }
}

impl Crate {
    /// Reads the crate whose root file is `root/lib` and follows its modules.
    pub fn read(root: &Path, lib: &Path) -> Result<Crate, String> {
        let mut c = Crate::default();
        c.read_file(root, lib, vec![], true, false)?;
        let parsed = std::mem::take(&mut c.parsed);
        for m in &parsed {
            c.collect_types(&m.path, &m.items);
            c.collect_traits(&m.items);
            c.modules.push(Module { file: m.file.clone(), path: m.path.clone(), insert_at: m.insert_at, unsure: m.unsure });
        }
        for (module, m) in parsed.iter().enumerate() {
            c.collect_functions(module, &m.items);
        }
        c.refuse_versions();
        c.left_out.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
        Ok(c)
    }

    fn read_file(&mut self, root: &Path, rel: &Path, path: Vec<String>, owns_dir: bool, unsure: bool) -> Result<(), String> {
        // The generated copy is written to the same relative path, so it must not leave the root.
        let rel = &normal(rel).ok_or_else(|| format!("{}: outside --root", rel.display()))?;
        let full = root.join(rel);
        let src = readable(fs::read_to_string(&full).map_err(|e| format!("{}: {e}", full.display()))?);
        let file = verus_syn::parse_file(&src).map_err(|e| {
            format!("{}:{}: {e}", full.display(), e.span().start().line)
        })?;
        self.sources.insert(rel.to_path_buf(), src);
        let dir = rel.parent().unwrap_or(Path::new("")).to_path_buf();
        let own = if owns_dir { dir.clone() } else { dir.join(rel.file_stem().unwrap_or_default()) };
        if compiled_out(&file.attrs) {
            return Ok(());
        }
        self.walk(root, rel, &dir, &own, path, file.items, None, unsure || may_be_missing(&file.attrs))
    }

    /// Records the `verus!` items of one module and visits the modules below it.
    #[allow(clippy::too_many_arguments)]
    fn walk(&mut self, root: &Path, rel: &Path, dir: &Path, own: &Path, path: Vec<String>, items: Vec<Item>, close: Option<usize>, mut unsure: bool) -> Result<(), String> {
        let mut verus: Vec<Item> = vec![];
        let mut insert_at = close;
        let mut inner = vec![];
        for item in items {
            self.note(rel, &item);
            match item {
                Item::Macro(m) if m.mac.path.segments.last().is_some_and(|s| s.ident == "verus") => {
                    if compiled_out(&m.attrs) {
                        continue;
                    }
                    unsure |= may_be_missing(&m.attrs);
                    let end = m.mac.delimiter.span().close().byte_range().start;
                    let f: verus_syn::File = verus_syn::parse2(m.mac.tokens.clone()).map_err(|e| {
                        format!("{}:{}: {e}", rel.display(), e.span().start().line)
                    })?;
                    insert_at = Some(end);
                    for i in f.items {
                        self.note(rel, &i);
                        if let Item::Mod(m) = i { inner.push((m, true)) } else { verus.push(i) }
                    }
                }
                Item::Mod(m) => inner.push((m, close.is_some())),
                other if close.is_some() => verus.push(other),
                _ => {}
            }
        }
        if let Some(at) = insert_at {
            self.parsed.push(Parsed { path: path.clone(), file: rel.to_path_buf(), items: verus, insert_at: at, unsure });
        }
        for (m, in_verus) in inner {
            if compiled_out(&m.attrs) {
                continue;
            }
            let unsure = unsure || may_be_missing(&m.attrs);
            let name = m.ident.to_string();
            self.names.modules.insert(name.clone());
            let mut p = path.clone();
            p.push(name.clone());
            if let Some((brace, items)) = m.content {
                let end = brace.span.close().byte_range().start;
                self.walk(root, rel, dir, &own.join(&name), p, items, in_verus.then_some(end), unsure)?;
                continue;
            }
            let given = m.attrs.iter().find_map(|a| {
                let verus_syn::Meta::NameValue(nv) = &a.meta else { return None };
                if !nv.path.is_ident("path") {
                    return None;
                }
                let s = nv.value.to_token_stream().to_string();
                Some(s.trim_matches('"').to_string())
            });
            let (file, owns) = match given {
                Some(g) => (dir.join(g), true),
                None => {
                    let flat = own.join(format!("{name}.rs"));
                    if root.join(&flat).is_file() { (flat, false) } else { (own.join(&name).join("mod.rs"), true) }
                }
            };
            self.read_file(root, &file, p, owns, unsure)?;
        }
        Ok(())
    }

    /// Notes the names an item brings, and what this tool will not look at.
    fn note(&mut self, file: &Path, item: &Item) {
        self.names.note(item);
        let mut leave = |attrs: &[Attribute], at: proc_macro2::Span, what: String| {
            if !compiled_out(attrs) {
                self.left_out.push(LeftOut { file: file.to_path_buf(), line: at.start().line, what });
            }
        };
        match item {
            Item::Impl(i) => {
                for x in &i.items {
                    match x {
                        ImplItem::Macro(m) => leave(&m.attrs, m.mac.path.span(), format!("{}!: a macro may contain functions", last_name(&m.mac.path))),
                        ImplItem::Const(c) if c.ensures.is_some() => leave(&c.attrs, c.ident.span(), format!("{}: contract of a constant", c.ident)),
                        ImplItem::Fn(f) if in_attribute(&f.attrs) => leave(&f.attrs, f.sig.ident.span(), format!("{}: contract in an attribute", f.sig.ident)),
                        ImplItem::Fn(f) if external(&i.attrs) => leave(&f.attrs, f.sig.ident.span(), format!("{}: Verus does not see it (external)", f.sig.ident)),
                        _ => {}
                    }
                }
            }
            Item::Static(x) if x.ensures.is_some() => leave(&x.attrs, x.ident.span(), format!("{}: contract of a static", x.ident)),
            Item::Macro(m) if m.ident.is_none() && !m.mac.path.segments.last().is_some_and(|s| s.ident == "verus") => {
                leave(&m.attrs, m.mac.path.span(), format!("{}!: a macro may contain functions", last_name(&m.mac.path)));
            }
            Item::Fn(f) if in_attribute(&f.attrs) => {
                leave(&f.attrs, f.sig.ident.span(), format!("{}: contract in an attribute", f.sig.ident));
            }
            Item::Trait(t) => {
                for ti in &t.items {
                    let TraitItem::Fn(f) = ti else { continue };
                    if f.default.is_some() && matches!(f.sig.mode, FnMode::Default | FnMode::Exec(_)) {
                        leave(&f.attrs, f.sig.ident.span(), format!("{}::{}: default body in a trait", t.ident, f.sig.ident));
                    }
                }
            }
            Item::AssumeSpecification(x) => {
                leave(&x.attrs, x.path.span(), format!("{}: assumed contract", x.path.to_token_stream().to_string().replace(' ', "")));
            }
            Item::Const(x) if x.ensures.is_some() => leave(&x.attrs, x.ident.span(), format!("{}: contract of a constant", x.ident)),
            _ => {}
        }
    }

    fn collect_types(&mut self, module: &[String], items: &[Item]) {
        for item in items {
            match item {
                Item::Struct(s) if !compiled_out(&s.attrs) => {
                    let fields = match &s.fields {
                        Fields::Named(n) => n.named.iter().map(|f| (f.ident.as_ref().unwrap().to_string(), f.ty.clone(), public(&f.vis))).collect(),
                        Fields::Unnamed(u) => u.unnamed.iter().enumerate().map(|(i, f)| (i.to_string(), f.ty.clone(), public(&f.vis))).collect(),
                        Fields::Unit => vec![],
                    };
                    let hidden = has_attr(&s.attrs, "external_body");
                    let inside = fields.iter().map(|f: &(String, Type, bool)| f.1.clone()).chain(defaults(&s.generics)).collect();
                    let (_, args, bounds) = s.generics.split_for_impl();
                    let all: Vec<String> = fields.iter().map(|f: &(String, Type, bool)| format!("{}: _", f.0)).collect();
                    let complete = below(&format!(
                        "proof fn gap_fields {} (x: {} {}) {} {{ let {} {{ {} }} = x; }}",
                        s.generics.to_token_stream(), s.ident, args.to_token_stream(), bounds.to_token_stream(), s.ident, all.join(", ")
                    )).and_then(|c| below(&c)).unwrap_or_default();
                    self.types.insert(s.ident.to_string(), StructInfo { fields: (!hidden).then_some(fields), module: module.to_vec(), parameters: looked_at(&s.generics), const_at: const_at(&s.generics), inside, complete });
                }
                Item::Enum(e) if !compiled_out(&e.attrs) => {
                    self.types.insert(e.ident.to_string(), StructInfo { fields: None, module: module.to_vec(), parameters: looked_at(&e.generics), const_at: const_at(&e.generics), inside: e.variants.iter().flat_map(|v| v.fields.iter().map(|f| f.ty.clone())).chain(defaults(&e.generics)).collect(), complete: String::new() });
                }
                Item::Type(t) if !compiled_out(&t.attrs) => {
                    self.aliases.insert(t.ident.to_string(), Alias { to: (*t.ty).clone(), module: module.to_vec(), parameters: looked_at(&t.generics), const_at: const_at(&t.generics), defaults: defaults(&t.generics).collect() });
                }
                _ => {}
            }
        }
    }

    fn collect_traits(&mut self, items: &[Item]) {
        for item in items {
            let Item::Trait(t) = item else { continue };
            for ti in &t.items {
                if let TraitItem::Fn(f) = ti && f.sig.spec.ensures.is_some() {
                    self.trait_ensures.insert((t.ident.to_string(), f.sig.ident.to_string()));
                }
            }
        }
    }

    fn collect_functions(&mut self, module: usize, items: &[Item]) {
        for item in items {
            match item {
                Item::Fn(f) if !compiled_out(&f.attrs) => {
                    self.add(module, None, None, &f.attrs, &f.sig, false);
                }
                Item::Impl(i) if !compiled_out(&i.attrs) && !external(&i.attrs) => {
                    let tr = i.trait_.as_ref().map(|(_, p, _)| p.clone());
                    let header = format!(
                        "impl {} {} {}",
                        i.generics.to_token_stream(),
                        i.self_ty.to_token_stream(),
                        i.generics.where_clause.to_token_stream()
                    );
                    for ii in &i.items {
                        let ImplItem::Fn(f) = ii else { continue };
                        if !compiled_out(&f.attrs) {
                            self.add(module, Some((&i.self_ty, header.clone(), &i.generics)), tr.as_ref(), &f.attrs, &f.sig, may_be_missing(&i.attrs));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Of two functions with one name only one exists, and the question would name that one twice.
    fn refuse_versions(&mut self) {
        let mut count: HashMap<String, usize> = HashMap::new();
        self.functions.iter().for_each(|f| *count.entry(f.identity.clone()).or_default() += 1);
        for f in &mut self.functions {
            if count[&f.identity] > 1 {
                f.question = None;
                f.verdict = Verdict::CouldNotAsk("the function exists in two versions".into());
            }
        }
    }

    fn add(&mut self, module: usize, owner: Option<(&Type, String, &verus_syn::Generics)>, tr: Option<&verus_syn::Path>, attrs: &[Attribute], sig: &Signature, unsure: bool) {
        if !matches!(sig.mode, FnMode::Default | FnMode::Exec(_)) {
            return;
        }
        let file = self.modules[module].file.clone();
        let line = sig.ident.span().start().line;
        let owner_name = owner.as_ref().and_then(|o| last_ident(o.0));
        let mut path = self.modules[module].path.clone();
        path.extend(owner_name.clone());
        path.push(sig.ident.to_string());
        let trait_ens = tr.is_some_and(|t| self.trait_ensures.contains(&(last_name(t), sig.ident.to_string())));
        let mut f = Function {
            name: path.join("::"),
            line,
            trusted: has_attr(attrs, "external_body"),
            has_ensures: sig.spec.ensures.is_some() || sig.spec.returns.is_some() || trait_ens,
            exception: exception_above(&self.sources[&file], line),
            verdict: Verdict::Unasked,
            question: None,
            identity: format!("{}|{}|{}|{}", self.modules[module].path.join("::"), owner.as_ref().map(|o| o.1.as_str()).unwrap_or(""), tr.map(|t| t.to_token_stream().to_string()).unwrap_or_default(), sig.ident),
            relies_on: BTreeSet::new(),
            module,
            file,
        };
        if unsure || self.modules[module].unsure || may_be_missing(attrs) {
            f.verdict = Verdict::CouldNotAsk("whether it exists depends on a cfg".into());
        } else if external(attrs) {
            f.verdict = Verdict::CouldNotAsk("Verus does not see this function (external)".into());
        } else {
            match self.question(&f, owner, owner_name, tr, sig) {
                Ok(Some((q, checks))) => {
                    f.question = Some(q);
                    for c in checks {
                        let k = self.checks.iter().position(|x| *x == c).unwrap_or_else(|| {
                            self.checks.push(c);
                            self.checks.len() - 1
                        });
                        f.relies_on.insert(k);
                    }
                }
                Ok(None) => f.verdict = Verdict::OutOfReach,
                Err(e) => f.verdict = Verdict::CouldNotAsk(e),
            }
        }
        self.functions.push(f);
    }

    fn question(&self, f: &Function, owner: Option<(&Type, String, &verus_syn::Generics)>, owner_name: Option<String>, tr: Option<&verus_syn::Path>, sig: &Signature) -> Result<Option<(Question, Vec<Check>)>, String> {
        let src = &self.sources[&f.file];
        let here = &self.modules[f.module].path;
        let mut params = vec![];
        let mut inputs = String::new();
        let mut references = HashSet::new();
        let mut pre = HashMap::new();
        let mut now = [HashMap::new(), HashMap::new()];
        let mut parts = vec![];
        let mut checks = vec![];
        let self_ty = owner.as_ref().map(|o| o.0.clone());
        let all: Vec<_> = std::iter::once(&sig.generics).chain(owner.iter().map(|o| o.2)).collect();
        let (generics, mut bounds) = from_outside(&all, &self.names, here);
        checks.append(&mut bounds);

        for arg in &sig.inputs {
            let name = arg_name(arg).ok_or("a parameter is a pattern")?;
            let (inner, by_mut) = match &arg.kind {
                FnArgKind::Receiver(r) => {
                    if r.colon_token.is_some() {
                        return Err("self has an explicit type".into());
                    }
                    (self_ty.clone().ok_or("self outside an impl")?, r.reference.is_some() && r.mutability.is_some())
                }
                FnArgKind::Typed(p) => match &*p.ty {
                    Type::Reference(r) if r.mutability.is_some() => ((*r.elem).clone(), true),
                    t => (t.clone(), false),
                },
            };
            let shown = if name == "self" { "Self".to_string() } else { below(&inner.to_token_stream().to_string())? };
            if shown.contains("impl ") {
                return Err("a parameter has an unnamed type (impl Trait)".into());
            }
            let mut walk = Walk { shared: matches!(&arg.kind, FnArgKind::Receiver(r) if r.reference.is_some() && !by_mut), ..Walk::default() };
            self.walk_type(&inner, here, &self_ty, &generics, &mut walk);
            if walk.has_mut {
                return Err("a parameter has a mutable reference inside its type".into());
            }
            if walk.has_pointer {
                return Err("a parameter has a raw pointer: the memory behind it is not compared".into());
            }
            if let Some(t) = walk.unknown {
                return Err(format!("something could change through {name}: the tool cannot see into {t}"));
            }
            let nothing = self.names.of(&self.resolve(&inner, &self_ty)).and_then(|n| self.types.get(&n)).and_then(|i| i.fields.as_ref()).is_some_and(|f| f.is_empty());
            if by_mut && nothing {
                return Err(format!("{name} has no fields, so a change through it cannot be compared"));
            }
            checks.append(&mut walk.checks);
            let base = format!("gap_in_{name}");
            inputs.push_str(&format!("{base}, "));
            if by_mut {
                params.push(format!("{base}_pre: &{shown}"));
                pre.insert(name.clone(), format!("&{base}_pre"));
                references.insert(name.clone());
                for (k, n) in now.iter_mut().enumerate() {
                    params.push(format!("{base}_post{}: &{shown}", k + 1));
                    n.insert(name.clone(), format!("&{base}_post{}", k + 1));
                }
                self.parts(&inner, &self_ty, here, &format!("{name} afterwards"), &format!("(*{base}_post1)"), &format!("(*{base}_post2)"), &mut parts);
            } else {
                let by_ref = matches!(&arg.kind, FnArgKind::Receiver(r) if r.reference.is_some());
                params.push(format!("{base}: {}{shown}", if by_ref { "&" } else { "" }));
                pre.insert(name.clone(), base.clone());
                for n in now.iter_mut() {
                    n.insert(name.clone(), base.clone());
                }
            }
        }

        if let ReturnType::Type(_, tracked, _, ty) = &sig.output {
            let shown = below(&ty.to_token_stream().to_string())?;
            if tracked.is_some() {
                return Err("the result is tracked".into());
            }
            if shown.contains("impl ") {
                return Err("the result has an unnamed type (impl Trait)".into());
            }
            let mut walk = Walk::default();
            self.walk_type(ty, here, &self_ty, &generics, &mut walk);
            checks.append(&mut walk.checks);
            if walk.has_mut {
                return Err("the result is a mutable reference".into());
            }
            if shown.trim() != "()" && shown.trim() != "!" {
                params.push(format!("gap_r1: {shown}"));
                params.push(format!("gap_r2: {shown}"));
                self.parts(ty, &self_ty, here, "result", "gap_r1", "gap_r2", &mut parts);
                if let Some(r) = return_name(sig) {
                    now[0].insert(r.clone(), "gap_r1".into());
                    now[1].insert(r, "gap_r2".into());
                }
            }
        }
        if parts.is_empty() {
            return Ok(None);
        }
        if sig.asyncness.is_some() {
            return Err("async function".into());
        }

        let mut requires = vec![];
        let mut outcome = [vec![], vec![]];
        if tr.is_some() && !owner_name.as_ref().is_some_and(|n| self.types.contains_key(n)) {
            return Err("trait implementation for a type of another crate".into());
        }
        if !references.is_empty() {
            if tr.is_some() {
                return Err("a trait function with a &mut argument".into());
            }
            let names: HashSet<String> = pre.keys().chain(now[0].keys()).cloned().collect();
            // In a precondition a `&mut` argument means its value before the call.
            let mut before = now[0].clone();
            before.extend(pre.clone());
            let copy = |c: &verus_syn::Specification, now: &HashMap<String, String>| {
                c.exprs.iter().try_for_each(|e| plain::clause(e, &plain::Names { renamed: &names, references: &references })).map_err(|e| format!("the contract contains {e}"))?;
                rename(&as_written(src, &c.exprs)?, &pre, now)
            };
            if let Some(r) = &sig.spec.requires {
                requires.push(copy(&r.exprs, &before)?);
            }
            for (k, o) in outcome.iter_mut().enumerate() {
                if let Some(e) = &sig.spec.ensures {
                    o.push(copy(&e.exprs, &now[k])?);
                }
                if let Some(e) = &sig.spec.returns {
                    o.push(format!("gap_r{} == ({})", k + 1, copy(&e.exprs, &before)?.trim_end_matches(',')));
                }
            }
        } else {
            let given: Vec<String> = parameters(&sig.generics).collect();
            let given = if given.is_empty() { String::new() } else { format!("::<{}>", given.join(", ")) };
            let function = match (&owner, tr) {
                (None, _) => format!("super::{}{given}", sig.ident),
                (Some(_), None) => format!("Self::{}{given}", sig.ident),
                (Some(_), Some(t)) => format!("<Self as {}>::{}{given}", below(&t.to_token_stream().to_string())?, sig.ident),
            };
            requires.push(format!("call_requires({function}, ({inputs}))"));
            for (k, o) in outcome.iter_mut().enumerate() {
                o.push(format!("call_ensures({function}, ({inputs}), gap_r{})", k + 1));
            }
        }
        let header = owner.as_ref().map(|o| o.1.clone());
        let question = Question {
            impl_header: header.map(|h| below(&h)).transpose()?,
            generics: below(&sig.generics.to_token_stream().to_string())?,
            where_clause: below(&sig.generics.where_clause.to_token_stream().to_string())?,
            params,
            requires,
            outcome,
            parts,
        };
        let twice = |m: &[String]| self.modules.iter().filter(|x| x.path == m).count() > 1;
        if twice(here) || checks.iter().any(|c| twice(&c.module)) {
            return Err("a module it needs exists in two versions".into());
        }
        Ok(Some((question, checks)))
    }

    /// Follows a type through aliases and fields, and notes what the compiler has to confirm.
    /// `here` is the module the type is written in, `generics` are the parameters it can use.
    fn walk_type(&self, ty: &Type, here: &[String], self_ty: &Option<Type>, generics: &Parameters, w: &mut Walk) {
        let next = |t: &Type, w: &mut Walk| self.walk_type(t, here, self_ty, generics, w);
        match ty {
            Type::Paren(t) => next(&t.elem, w),
            Type::Group(t) => next(&t.elem, w),
            Type::Array(t) => next(&t.elem, w),
            Type::Slice(t) => next(&t.elem, w),
            Type::Tuple(t) => t.elems.iter().for_each(|e| next(e, w)),
            Type::Reference(t) if t.mutability.is_some() => {
                w.has_mut |= !w.shared;
                next(&t.elem, w);
            }
            Type::Reference(t) => {
                let outside = std::mem::replace(&mut w.shared, true);
                next(&t.elem, w);
                w.shared = outside;
            }
            Type::Never(_) | Type::BareFn(_) => {}
            // Also behind a `&`: the memory it points to can change.
            Type::Ptr(_) => w.has_pointer = true,
            Type::Path(p) => {
                let single = p.qself.is_none() && p.path.segments.len() == 1;
                if let (true, Some(harmless)) = (single, generics.get(&last_name(&p.path))) {
                    if !harmless {
                        w.unknown = Some(format!("the type parameter {}", last_name(&p.path)));
                    }
                    return;
                }
                let n = self.names.of(ty).unwrap_or_default();
                let const_at = self.types.get(&n).map(|t| &t.const_at).or(self.aliases.get(&n).map(|a| &a.const_at));
                for (i, a) in given_args(ty).iter().enumerate() {
                    if let (Some(a), false) = (a, const_at.is_some_and(|c| c.get(i) == Some(&true))) {
                        next(a, w);
                    }
                }
                if n == "Self" {
                    if let (Some(t), true) = (self_ty, w.seen.insert((n, w.shared))) {
                        self.walk_type(t, here, &None, generics, w);
                    }
                } else if let Some((_, std)) = STD_TYPES.iter().find(|s| s.0 == n) {
                    if single && !std.is_empty() {
                        w.checks.push(name_check(here, &p.path, std));
                    }
                } else if let Some(a) = self.aliases.get(&n) {
                    w.checks.push(name_check(here, &p.path, &crate_path(&a.module, &n)));
                    if w.seen.insert((n, w.shared)) {
                        std::iter::once(&a.to).chain(&a.defaults).for_each(|t| self.walk_type(t, &a.module, &None, &a.parameters, w));
                    }
                } else if let Some(info) = self.types.get(&n) {
                    w.checks.push(name_check(here, &p.path, &crate_path(&info.module, &n)));
                    if w.seen.insert((n.clone(), w.shared)) {
                        if info.fields.is_some() {
                            w.checks.push(Check {
                                module: info.module.clone(),
                                code: info.complete.clone(),
                                doubt: format!("the fields of {n} could not be confirmed"),
                            });
                        }
                        info.inside.iter().for_each(|t| self.walk_type(t, &info.module, &None, &info.parameters, w));
                    }
                } else if single && PLAIN.contains(&n.as_str()) {
                    w.checks.push(name_check(here, &p.path, &plain_path(&n)));
                } else {
                    w.unknown = Some(ty.to_token_stream().to_string());
                }
            }
            _ => w.unknown = Some(ty.to_token_stream().to_string()),
        }
    }

    /// Adds one comparison per field for a struct of this crate, else one for the whole value.
    #[allow(clippy::too_many_arguments)]
    fn parts(&self, ty: &Type, self_ty: &Option<Type>, here: &[String], label: &str, a: &str, b: &str, out: &mut Vec<(String, String)>) {
        if let Some(fields) = self.open_fields(ty, self_ty, here) {
            for (n, t) in &fields {
                let (x, y) = (format!("{a}.{n}"), format!("{b}.{n}"));
                out.push((format!("{label}.{n}"), self.equal(t, &Some(self.resolve(ty, self_ty)), here, &x, &y, 0)));
            }
            if !fields.is_empty() {
                return;
            }
        }
        let t = self.resolve(ty, self_ty);
        let cases: &[(&str, &str)] = match self.names.of(&t).as_deref() {
            Some("Option") => &[("Some", "value in Some")],
            Some("Result") => &[("Ok", "value in Ok"), ("Err", "value in Err")],
            _ => &[],
        };
        let args = type_args(&t);
        if cases.is_empty() || args.len() != cases.len() {
            out.push((label.to_string(), self.equal(ty, self_ty, here, a, b, 0)));
            return;
        }
        let first = cases[0].0;
        let other = if first == "Ok" { "Err" } else { "None" };
        out.push((format!("{label}: {first} or {other}"), format!("({a} is {first}) == ({b} is {first})")));
        for ((case, name), arg) in cases.iter().zip(&args) {
            let eq = self.equal(arg, self_ty, here, &format!("{a}->{case}_0"), &format!("{b}->{case}_0"), 1);
            out.push((format!("{label}: {name}"), format!("({a} is {case} && {b} is {case}) ==> ({eq})")));
        }
    }

    fn resolve(&self, ty: &Type, self_ty: &Option<Type>) -> Type {
        let mut t = ty.clone();
        for _ in 0..8 {
            t = match &t {
                Type::Paren(p) => (*p.elem).clone(),
                Type::Group(g) => (*g.elem).clone(),
                _ => match self.names.of(&t) {
                    Some(n) if n == "Self" && self_ty.is_some() => self_ty.clone().unwrap(),
                    Some(n) if self.aliases.contains_key(&n) => self.aliases[&n].to.clone(),
                    _ => return t,
                },
            };
        }
        t
    }

    fn open_fields(&self, ty: &Type, self_ty: &Option<Type>, here: &[String]) -> Option<Vec<(String, Type)>> {
        let t = self.resolve(ty, self_ty);
        let info = self.types.get(&self.names.of(&t)?)?;
        let fields = info.fields.as_ref()?;
        let inside = here.starts_with(&info.module);
        fields.iter().all(|f| f.2 || inside).then(|| fields.iter().map(|f| (f.0.clone(), f.1.clone())).collect())
    }

    /// True if `==` is too strict: arrays and vectors are equal in Verus only by their view.
    fn has_sequence(&self, ty: &Type, self_ty: &Option<Type>, seen: &mut HashSet<String>) -> bool {
        match self.resolve(ty, self_ty) {
            Type::Array(_) | Type::Slice(_) => true,
            Type::Reference(r) => self.has_sequence(&r.elem, self_ty, seen),
            Type::Tuple(t) => t.elems.iter().any(|e| self.has_sequence(e, self_ty, seen)),
            t => {
                let Some(n) = self.names.of(&t) else { return false };
                if matches!(n.as_str(), "Vec" | "String" | "str") {
                    return true;
                }
                if type_args(&t).iter().any(|a| self.has_sequence(a, self_ty, seen)) {
                    return true;
                }
                seen.insert(n.clone())
                    && self.types.get(&n).and_then(|i| i.fields.as_ref()).is_some_and(|f| f.iter().any(|f| self.has_sequence(&f.1, &Some(t.clone()), seen)))
            }
        }
    }

    fn equal(&self, ty: &Type, self_ty: &Option<Type>, here: &[String], a: &str, b: &str, depth: usize) -> String {
        let t = self.resolve(ty, self_ty);
        if depth > 6 || !self.has_sequence(&t, self_ty, &mut HashSet::new()) {
            return format!("{a} == {b}");
        }
        let elements = |e: &Type| {
            if !self.has_sequence(e, self_ty, &mut HashSet::new()) {
                return format!("{} =~= {}", view(a), view(b));
            }
            let i = format!("gap_i{depth}");
            let (a, b) = (view(a), view(b));
            let inner = self.equal(e, self_ty, here, &format!("{a}[{i}]"), &format!("{b}[{i}]"), depth + 1);
            format!("({a}.len() == {b}.len() && forall|{i}: int| #![trigger {a}[{i}]] #![trigger {b}[{i}]] 0 <= {i} < {a}.len() ==> ({inner}))")
        };
        match &t {
            Type::Array(x) => elements(&x.elem),
            Type::Slice(x) => elements(&x.elem),
            Type::Reference(r) => self.equal(&r.elem, self_ty, here, a, b, depth + 1),
            Type::Tuple(x) => {
                let v: Vec<String> = x.elems.iter().enumerate().map(|(i, e)| format!("({})", self.equal(e, self_ty, here, &format!("{a}.{i}"), &format!("{b}.{i}"), depth + 1))).collect();
                v.join(" && ")
            }
            _ => {
                let n = self.names.of(&t).unwrap_or_default();
                let args = type_args(&t);
                match (n.as_str(), args.as_slice()) {
                    ("Vec", [e, ..]) => elements(e),
                    ("String" | "str", _) => format!("{} =~= {}", view(a), view(b)),
                    ("Option", [e]) => format!(
                        "(({a} is Some) == ({b} is Some)) && ({a} is Some ==> ({}))",
                        self.equal(e, self_ty, here, &format!("{a}->Some_0"), &format!("{b}->Some_0"), depth + 1)
                    ),
                    ("Result", [o, e]) => format!(
                        "(({a} is Ok) == ({b} is Ok)) && ({a} is Ok ==> ({})) && ({a} is Err ==> ({}))",
                        self.equal(o, self_ty, here, &format!("{a}->Ok_0"), &format!("{b}->Ok_0"), depth + 1),
                        self.equal(e, self_ty, here, &format!("{a}->Err_0"), &format!("{b}->Err_0"), depth + 1)
                    ),
                    _ => match self.open_fields(&t, self_ty, here) {
                        Some(f) if !f.is_empty() => {
                            let v: Vec<String> = f.iter().map(|(n, ft)| format!("({})", self.equal(ft, &Some(t.clone()), here, &format!("{a}.{n}"), &format!("{b}.{n}"), depth + 1))).collect();
                            v.join(" && ")
                        }
                        _ => format!("{a} == {b}"),
                    },
                }
            }
        }
    }

    /// Writes the sources with one question module per source module.
    pub fn generate(&self) -> Generated {
        let mut g = Generated { files: self.sources.clone(), origins: HashMap::new(), modules: vec![], proofs: 0 };
        let mut inserts: BTreeMap<PathBuf, Vec<(usize, Vec<Line>)>> = BTreeMap::new();
        for (m, module) in self.modules.iter().enumerate() {
            let asked: Vec<usize> = (0..self.functions.len())
                .filter(|&i| self.functions[i].module == m && self.functions[i].question.is_some() && self.functions[i].verdict == Verdict::Unasked)
                .collect();
            let checks: Vec<usize> = (0..self.checks.len())
                .filter(|&k| self.checks[k].module == module.path)
                .filter(|&k| self.functions.iter().any(|f| f.verdict == Verdict::Unasked && f.relies_on.contains(&k)))
                .collect();
            if asked.is_empty() && checks.is_empty() {
                continue;
            }
            let mut lines = vec![(String::new(), None), (format!("mod {GAP_MODULE} {{"), None), ("#[allow(unused_imports)] use super::*; #[allow(unused_imports)] use ::vstd as gap_vstd;".to_string(), None)];
            for k in checks {
                let c = &self.checks[k];
                lines.push((format!("mod gap_check_{k} {{ #[allow(unused_imports)] use super::super::*; {} }}", c.code), Some(Origin::Check(k))));
            }
            for i in asked {
                let q = self.functions[i].question.as_ref().unwrap();
                g.proofs += 2;
                for possible in [false, true] {
                    let all = if possible { Origin::Possible(i) } else { Origin::Question(i) };
                    let mut push = |s: String| lines.push((s, Some(all.clone())));
                    if let Some(h) = &q.impl_header {
                        push(format!("{h} {{"));
                    }
                    let kind = if possible { "possible" } else { "same" };
                    push(format!("proof fn gap_{kind}_{i} {} ({}) {}", q.generics, q.params.join(", "), q.where_clause));
                    push("requires".into());
                    let second: &[String] = if possible { &[] } else { &q.outcome[1] };
                    for c in q.requires.iter().chain(&q.outcome[0]).chain(second) {
                        push(format!("{},", c.trim_end().trim_end_matches(',')));
                    }
                    push("true,".into());
                    push("ensures".into());
                    if possible {
                        push("false,".into());
                    } else {
                        for (k, (_, eq)) in q.parts.iter().enumerate() {
                            lines.push((format!("({eq}),"), Some(Origin::Part(i, k))));
                        }
                    }
                    lines.push(("{ }".into(), Some(all.clone())));
                    if q.impl_header.is_some() {
                        lines.push(("}".into(), Some(all)));
                    }
                }
            }
            lines.push(("}".into(), None));
            let mut path = module.path.clone();
            path.push(GAP_MODULE.into());
            g.modules.push(path.join("::"));
            inserts.entry(module.file.clone()).or_default().push((module.insert_at, lines));
        }
        for (file, mut ins) in inserts {
            ins.sort_by_key(|x| x.0);
            let src = &self.sources[&file];
            let (mut out, mut at) = (String::new(), 0);
            for (pos, lines) in ins {
                out.push_str(&src[at..pos]);
                at = pos;
                let first = out.matches('\n').count() + 1;
                for (n, (s, origin)) in (first..).zip(lines) {
                    let s = s.replace('\n', " ");
                    if let Some(o) = origin {
                        g.origins.insert((file.clone(), n), o);
                    }
                    out.push_str(&s);
                    out.push('\n');
                }
            }
            out.push_str(&src[at..]);
            g.files.insert(file, out);
        }
        g
    }

    /// Verus refused a line: the questions that need it cannot be asked. False if nothing changed.
    pub fn refuse(&mut self, o: &Origin, message: &str) -> bool {
        let mut changed = false;
        for (i, f) in self.functions.iter_mut().enumerate() {
            let why = match o {
                Origin::Check(k) if f.relies_on.contains(k) => self.checks[*k].doubt.clone(),
                Origin::Question(q) | Origin::Part(q, _) | Origin::Possible(q) if *q == i => format!("Verus refused the question: {message}"),
                _ => continue,
            };
            if f.verdict == Verdict::Unasked {
                f.verdict = Verdict::CouldNotAsk(why);
                changed = true;
            }
        }
        changed
    }

    /// Name of a compared part, for the report.
    pub fn part_label(&self, function: usize, part: usize) -> String {
        self.functions[function].question.as_ref().map(|q| q.parts[part].0.clone()).unwrap_or_default()
    }
}

fn last_name(p: &verus_syn::Path) -> String {
    p.segments.last().map(|s| s.ident.to_string()).unwrap_or_default()
}

fn crate_path(module: &[String], name: &str) -> String {
    ["crate"].into_iter().chain(module.iter().map(String::as_str)).chain([name]).collect::<Vec<_>>().join("::")
}

/// Compiles only if `written`, read in module `here`, is `target`: two glob imports may bring in
/// the same name only if both mean the same item.
fn name_check(here: &[String], written: &verus_syn::Path, target: &str) -> Check {
    let name = last_name(written);
    let segs: Vec<String> = written.segments.iter().map(|s| s.ident.to_string()).collect();
    // The check stands three modules below `here`: in `verus_gap::gap_check_<n>::gap_name`.
    let seen = match segs[0].as_str() {
        _ if !target.starts_with("crate") => "super::super::super::*".to_string(),
        "crate" => segs.join("::"),
        "self" => format!("super::super::super::{}", segs[1..].join("::")),
        _ => format!("super::super::super::{}", segs.join("::")),
    };
    let alloc = if target.starts_with("gap_alloc") { "extern crate alloc as gap_alloc; use self::" } else { "use " };
    Check {
        module: here.to_vec(),
        code: format!("#[allow(unused_imports)] mod gap_name {{ use {seen}; mod target {{ {alloc}{target}; mod both {{ use super::*; use super::super::*; use self::{name} as GapSame; }} }} }}"),
        doubt: format!("unsure: in {} the name {name} could come from another import or a macro", crate_path(here, "").trim_end_matches("::")),
    }
}

/// A relative path without `.` and `..`; `None` if it is absolute or leaves its start.
fn normal(p: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(x) => out.push(x),
            Component::CurDir => {}
            Component::ParentDir if out.pop() => {}
            _ => return None,
        }
    }
    Some(out)
}

/// `a@` could mean a `view` of the crate itself. No leading `::`: `#![trigger ::vstd` would read as one path.
fn view(a: &str) -> String {
    format!("gap_vstd::view::View::view(&{a})")
}

fn public(v: &Visibility) -> bool {
    matches!(v, Visibility::Public(_))
}

fn pat_name(p: &Pat) -> Option<String> {
    match p {
        Pat::Ident(i) if i.subpat.is_none() => Some(i.ident.to_string()),
        _ => None,
    }
}

fn arg_name(a: &verus_syn::FnArg) -> Option<String> {
    match &a.kind {
        FnArgKind::Receiver(_) => Some("self".into()),
        FnArgKind::Typed(p) => pat_name(&p.pat),
    }
}

fn return_name(sig: &Signature) -> Option<String> {
    match &sig.output {
        ReturnType::Type(_, _, Some(b), _) => pat_name(&b.1),
        _ => None,
    }
}

fn exception_above(src: &str, line: usize) -> Option<String> {
    let lines: Vec<&str> = src.lines().collect();
    lines[..line.saturating_sub(1).min(lines.len())]
        .iter()
        .rev()
        .take_while(|l| matches!(l.trim_start().as_bytes().first(), Some(b'/' | b'#')))
        .find_map(|l| l.split_once(EXCEPTION).map(|x| x.1.trim().to_string()))
        .filter(|r| !r.is_empty())
}
