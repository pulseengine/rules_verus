//! The contract clauses whose text the tool may copy.
//!
//! Everything that is not listed here is refused with a reason. A form the tool does not know
//! costs a verdict, but it cannot lead to a wrong one.

use std::collections::HashSet;
use verus_syn::{BinOp, Block, ClosureArg, Expr, Member, Pat, Path, Stmt, UnOp};

type Answer = Result<(), String>;

/// `names` are the arguments and the result: they get other names in the copy, so nothing else
/// in the clause may carry one of them.
pub fn clause(e: &Expr, names: &HashSet<String>) -> Answer {
    let go = |e: &Expr| clause(e, names);
    match e {
        Expr::Lit(_) => Ok(()),
        Expr::Path(p) if p.qself.is_none() => path(&p.path),
        Expr::Paren(x) => go(&x.expr),
        Expr::Group(x) => go(&x.expr),
        Expr::Block(x) if x.label.is_none() => block(&x.block, names),
        Expr::Tuple(x) => x.elems.iter().try_for_each(go),
        Expr::Array(x) => x.elems.iter().try_for_each(go),
        Expr::Unary(x) => match (&x.op, &*x.expr) {
            (UnOp::Not(_) | UnOp::Neg(_) | UnOp::Deref(_), e) => go(e),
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
            go(&x.left)?;
            go(&x.right)
        }
        Expr::BigAnd(x) => x.exprs.iter().try_for_each(|e| go(&e.expr)),
        Expr::BigOr(x) => x.exprs.iter().try_for_each(|e| go(&e.expr)),
        Expr::Cast(x) => go(&x.expr),
        Expr::Field(x) => go(&x.base),
        Expr::GetField(x) => go(&x.base),
        Expr::View(x) => go(&x.expr),
        Expr::Is(x) => go(&x.base),
        Expr::IsNot(x) => go(&x.base),
        Expr::Reference(x) if x.mutability.is_none() => go(&x.expr),
        Expr::Index(x) => {
            go(&x.expr)?;
            go(&x.index)
        }
        Expr::Call(x) => {
            go(&x.func)?;
            x.args.iter().try_for_each(go)
        }
        Expr::MethodCall(x) => {
            go(&x.receiver)?;
            x.args.iter().try_for_each(go)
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
                if matches!(&f.member, Member::Named(n) if f.colon_token.is_none() && names.contains(&n.to_string())) {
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

fn block(b: &Block, names: &HashSet<String>) -> Answer {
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

fn pattern(p: &Pat, names: &HashSet<String>) -> Answer {
    let go = |p: &Pat| pattern(p, names);
    match p {
        Pat::Wild(_) | Pat::Rest(_) | Pat::Lit(_) => Ok(()),
        Pat::Ident(i) if names.contains(&i.ident.to_string()) => Err(format!("a second meaning of the name {}", i.ident)),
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
