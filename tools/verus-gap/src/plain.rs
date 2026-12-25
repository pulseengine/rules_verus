//! The contract clauses whose text the tool may copy.
//!
//! Everything that is not listed here is refused with a reason. A form the tool does not know
//! costs a verdict, but it cannot lead to a wrong one.

use std::collections::HashSet;
use verus_syn::{BinOp, Block, ClosureArg, Expr, Member, Pat, Path, Stmt, UnOp};

type Answer = Result<(), String>;

pub struct Names<'a> {
    /// The arguments and the result: they get other names in the copy, so nothing else in the
    /// clause may carry one of them.
    pub renamed: &'a HashSet<String>,
    /// The `&mut` arguments.
    pub references: &'a HashSet<String>,
}

impl Names<'_> {
    /// `x` or `old(x)` for a `&mut` argument.
    fn reference(&self, e: &Expr) -> bool {
        match e {
            Expr::Path(p) => p.path.get_ident().is_some_and(|n| self.references.contains(&n.to_string())),
            Expr::Call(c) => matches!(&*c.func, Expr::Path(f) if f.path.is_ident("old")) && c.args.len() == 1 && self.reference(&c.args[0]),
            _ => false,
        }
    }
}

/// The copy holds a `&T` where the contract has a `&mut T`. That makes no difference where the
/// value itself is used; anywhere else the reference could reach another method.
pub fn clause(e: &Expr, names: &Names) -> Answer {
    if names.reference(e) {
        return Err("a &mut argument used as a reference".into());
    }
    let go = |e: &Expr| clause(e, names);
    let value = |e: &Expr| if names.reference(e) { Ok(()) } else { clause(e, names) };
    match e {
        Expr::Lit(_) => Ok(()),
        Expr::Path(p) if p.qself.is_none() => path(&p.path),
        Expr::Paren(x) => go(&x.expr),
        Expr::Group(x) => go(&x.expr),
        Expr::Block(x) if x.label.is_none() => block(&x.block, names),
        Expr::Tuple(x) => x.elems.iter().try_for_each(go),
        Expr::Array(x) => x.elems.iter().try_for_each(go),
        Expr::Unary(x) => match (&x.op, &*x.expr) {
            (UnOp::Deref(_), e) => value(e),
            (UnOp::Not(_) | UnOp::Neg(_), e) => go(e),
            (UnOp::Forall(_) | UnOp::Exists(_) | UnOp::Choose(_), Expr::Closure(c)) => {
                c.inputs.iter().try_for_each(|i: &ClosureArg| pattern(&i.pat, names))?;
                go(&c.body)
            }
            _ => Err("an operator the tool does not know".into()),
        },
        Expr::Binary(x) => {
            if matches!(x.op, BinOp::AddAssign(_) | BinOp::SubAssign(_) | BinOp::MulAssign(_)) {
                return Err("an assignment".into());
            }
            // Arithmetic and comparisons by size call a method, too.
            let side = |e: &Expr| if matches!(x.op, BinOp::Eq(_) | BinOp::Ne(_)) { value(e) } else { go(e) };
            side(&x.left)?;
            side(&x.right)
        }
        Expr::BigAnd(x) => x.exprs.iter().try_for_each(|e| go(&e.expr)),
        Expr::BigOr(x) => x.exprs.iter().try_for_each(|e| go(&e.expr)),
        Expr::Cast(x) => go(&x.expr),
        Expr::Field(x) => value(&x.base),
        Expr::GetField(x) => value(&x.base),
        Expr::View(x) => value(&x.expr),
        Expr::Is(x) => value(&x.base),
        Expr::IsNot(x) => value(&x.base),
        Expr::Reference(x) if x.mutability.is_none() => go(&x.expr),
        Expr::Index(x) => {
            value(&x.expr)?;
            go(&x.index)
        }
        Expr::Call(x) => {
            go(&x.func)?;
            x.args.iter().try_for_each(value)
        }
        Expr::MethodCall(x) => {
            value(&x.receiver)?;
            x.args.iter().try_for_each(value)
        }
        Expr::If(x) => {
            go(&x.cond)?;
            block(&x.then_branch, names)?;
            x.else_branch.iter().try_for_each(|e| go(&e.1))
        }
        Expr::Match(x) => {
            go(&x.expr)?;
            x.arms.iter().try_for_each(|a| {
                pattern(&a.pat, names)?;
                a.guard.iter().try_for_each(|g| go(&g.1))?;
                go(&a.body)
            })
        }
        Expr::Matches(x) => {
            go(&x.lhs)?;
            pattern(&x.pat, names)?;
            x.op_expr.iter().try_for_each(|o| go(&o.rhs))
        }
        Expr::Struct(x) if x.qself.is_none() => {
            path(&x.path)?;
            for f in &x.fields {
                if matches!(&f.member, Member::Named(n) if f.colon_token.is_none() && names.renamed.contains(&n.to_string())) {
                    return Err("a short form of a struct field".into());
                }
                go(&f.expr)?;
            }
            x.rest.iter().try_for_each(|e| go(e))
        }
        Expr::Macro(x) => Err(format!("the macro {}!", x.mac.path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default())),
        Expr::Closure(_) => Err("a closure".into()),
        _ => Err("a form the tool does not know".into()),
    }
}

fn block(b: &Block, names: &Names) -> Answer {
    b.stmts.iter().try_for_each(|s| match s {
        Stmt::Expr(e, None) => clause(e, names),
        Stmt::Local(l) => {
            pattern(&l.pat, names)?;
            l.init.iter().try_for_each(|i| clause(&i.expr, names))
        }
        _ => Err("a statement in a clause".into()),
    })
}

fn path(p: &Path) -> Answer {
    // `super` and `self` mean another module where the copy stands.
    let relative = |s: &verus_syn::PathSegment| s.ident == "super" || (s.ident == "self" && p.segments.len() > 1);
    if p.segments.iter().any(relative) { Err("a relative path".into()) } else { Ok(()) }
}

fn pattern(p: &Pat, names: &Names) -> Answer {
    let go = |p: &Pat| pattern(p, names);
    match p {
        Pat::Wild(_) | Pat::Rest(_) | Pat::Lit(_) => Ok(()),
        Pat::Ident(i) if names.renamed.contains(&i.ident.to_string()) => Err(format!("a second meaning of the name {}", i.ident)),
        Pat::Ident(i) if i.ident.to_string().starts_with("gap_") => Err("a name the tool uses itself".into()),
        Pat::Ident(i) => i.subpat.iter().try_for_each(|s| go(&s.1)),
        Pat::Type(t) => go(&t.pat),
        Pat::Paren(x) => go(&x.pat),
        Pat::Reference(x) => go(&x.pat),
        Pat::Tuple(x) => x.elems.iter().try_for_each(go),
        Pat::Or(x) => x.cases.iter().try_for_each(go),
        Pat::Path(x) if x.qself.is_none() => path(&x.path),
        Pat::TupleStruct(x) if x.qself.is_none() => {
            path(&x.path)?;
            x.elems.iter().try_for_each(go)
        }
        Pat::Struct(x) if x.qself.is_none() => {
            path(&x.path)?;
            x.fields.iter().try_for_each(|f| go(&f.pat))
        }
        _ => Err("a pattern the tool does not know".into()),
    }
}
