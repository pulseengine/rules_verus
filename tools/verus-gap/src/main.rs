//! `verus-gap --verus <binary> --root <dir> --lib <file> --out <new dir> [--json <file>] [-- <verus options>]`

use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use verus_gap::{Answers, Crate, Origin, Verdict};

const USAGE: &str = "verus-gap: list Verus contracts that leave the result of a function open

usage: verus-gap --verus <binary> --root <dir> --lib <file> --out <new dir>
                 [--json <file>] [-- <verus options>]

  --root   folder that holds every source file of the crate
  --lib    root file of the crate, relative to --root
  --out    folder to create for the generated copy; it must not exist yet
  --json   also write the report as JSON

A function that is loose on purpose gets a comment directly above it:
  // verus-gap: open because <reason>

exit codes: 0 the report is complete (open contracts do not change this)
            2 no report: wrong usage, unreadable source, or Verus did not answer";

const NO_SECOND: &str = "no second outcome found";
/// Printed with every report, because the verdict is easily read as "right".
const LIMIT: &str = "\"no second outcome found\" is never proof that a contract is right, and the tool may have missed one: see its limits in the README.";

struct Args {
    verus: PathBuf,
    root: PathBuf,
    lib: PathBuf,
    out: PathBuf,
    json: Option<PathBuf>,
    extra: Vec<String>,
}

fn args() -> Result<Args, String> {
    let mut seen: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut extra = vec![];
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" => extra = it.by_ref().collect(),
            "--verus" | "--root" | "--lib" | "--out" | "--json" => {
                let v = it.next().ok_or(format!("{a} needs a value"))?;
                seen.insert(a, v.into());
            }
            _ => return Err(format!("unknown argument {a}\n\n{USAGE}")),
        }
    }
    let mut need = |k: &str| seen.remove(k).ok_or(format!("{k} is missing\n\n{USAGE}"));
    Ok(Args { verus: need("--verus")?, root: need("--root")?, lib: need("--lib")?, out: need("--out")?, json: seen.remove("--json"), extra })
}

fn main() -> ExitCode {
    if std::env::args().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match args().and_then(|a| run(&a)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("verus-gap: {e}");
            ExitCode::from(2)
        }
    }
}

struct Answer {
    failed: Vec<(PathBuf, usize)>,
    limited: Vec<(PathBuf, usize)>,
    other: Vec<(String, Vec<(PathBuf, usize)>)>,
    /// Verified and failed proof functions; `None` if Verus stopped before proving.
    results: Option<(usize, usize)>,
    raw: String,
}

fn ask(a: &Args, dir: &Path, modules: &[String]) -> Result<Answer, String> {
    let mut c = Command::new(&a.verus);
    c.arg("--crate-type=lib").args(["--multiple-errors", "200", "--error-format=json"]);
    for m in modules {
        c.args(["--verify-only-module", m]);
    }
    let out = c.args(&a.extra).arg(dir.join(&a.lib)).output().map_err(|e| format!("{}: {e}", a.verus.display()))?;
    if out.status.code().is_none() {
        return Err(format!("Verus did not end by itself ({})", out.status));
    }
    let raw = format!("{}\n{}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    let mut ans = Answer { failed: vec![], limited: vec![], other: vec![], results: None, raw: raw.clone() };
    for line in raw.lines() {
        if let Some(r) = line.strip_prefix("verification results:: ") {
            let n: Vec<usize> = r.split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse().ok()).collect();
            if let [v, e, ..] = n[..] {
                ans.results = Some((v, e));
            }
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["level"] != "error" {
            continue;
        }
        let msg = v["message"].as_str().unwrap_or("").to_string();
        let mut places = vec![];
        for s in v["spans"].as_array().into_iter().flatten() {
            let mut s = s;
            // An error inside a macro points at the macro; the written line is in the expansion.
            while !s["expansion"].is_null() && !Path::new(s["file_name"].as_str().unwrap_or("")).starts_with(dir) {
                s = &s["expansion"]["span"];
            }
            let file = PathBuf::from(s["file_name"].as_str().unwrap_or(""));
            if let Ok(rel) = file.strip_prefix(dir) {
                places.push((clean(rel), s["line_start"].as_u64().unwrap_or(0) as usize));
            }
        }
        if msg.starts_with("postcondition not satisfied") {
            ans.failed.extend(places);
        } else if msg.to_lowercase().contains("resource limit") || msg.contains("rlimit") {
            ans.limited.extend(places);
        } else if !msg.starts_with("aborting due to") {
            ans.other.push((msg, places));
        }
    }
    Ok(ans)
}

fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => { out.pop(); }
            other => out.push(other),
        }
    }
    out
}

fn run(a: &Args) -> Result<(), String> {
    if a.extra.iter().any(|x| x.starts_with("--cfg")) {
        return Err("--cfg is not supported: the tool reads the sources without features".into());
    }
    // Not `exists()`: that is false for a link to nowhere.
    if a.out.symlink_metadata().is_ok() {
        return Err(format!("{} exists already; name a new folder", a.out.display()));
    }
    let mut krate = Crate::read(&a.root, &a.lib)?;
    fs::create_dir_all(&a.out).map_err(|e| e.to_string())?;
    let dir = a.out.canonicalize().map_err(|e| e.to_string())?;
    let mut round = 0;
    loop {
        round += 1;
        let g = krate.generate();
        for (rel, text) in &g.files {
            let p = dir.join(rel);
            fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
            fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        if g.proofs == 0 {
            break;
        }
        let ans = ask(a, &dir, &g.modules)?;
        fs::write(dir.join(format!("verus-{round}.log")), &ans.raw).map_err(|e| e.to_string())?;
        let find = |ps: &[(PathBuf, usize)]| -> Vec<Origin> { ps.iter().filter_map(|p| g.origins.get(p).cloned()).collect() };

        // Verus refused the text of some questions: leave those out and ask again.
        if !ans.other.is_empty() || ans.results.is_none() {
            let mut dropped = false;
            for (msg, places) in &ans.other {
                for o in find(places) {
                    dropped |= krate.refuse(&o, msg.lines().next().unwrap_or(""));
                }
            }
            if !dropped {
                let why = ans.other.first().map_or("no result line", |x| x.0.as_str());
                return Err(format!("Verus gave no answer ({why}); see {}/verus-{round}.log", dir.display()));
            }
            continue;
        }

        let mut got = Answers::default();
        for o in find(&ans.failed) {
            match o {
                Origin::Part(i, k) => {
                    got.open.entry(i).or_default().insert(k);
                }
                Origin::Question(i) => {
                    got.not_same.insert(i);
                }
                Origin::Possible(i) => {
                    got.possible.insert(i);
                }
                // Counted below as an error without a place.
                Origin::Check(_) => {}
            }
        }
        for o in find(&ans.limited) {
            match o {
                Origin::Possible(i) => got.slow_possible.insert(i),
                Origin::Part(i, _) | Origin::Question(i) => got.slow.insert(i),
                Origin::Check(_) => false,
            };
        }
        // Every question must have been answered: a lost one must not look answered.
        let failed: HashSet<_> = got.not_same.iter().chain(got.open.keys()).chain(&got.slow).copied().collect();
        let refuted = failed.len() + got.possible.union(&got.slow_possible).count();
        let (v, e) = ans.results.unwrap();
        if v + e != g.proofs || e != refuted {
            return Err(format!("{} proofs written, Verus reports {v} verified and {e} errors, {refuted} of them placed; see {}/verus-{round}.log", g.proofs, dir.display()));
        }
        for i in 0..krate.functions.len() {
            if krate.functions[i].verdict == Verdict::Unasked {
                krate.functions[i].verdict = got.verdict(i, |k| krate.part_label(i, k));
            }
        }
        break;
    }
    report(a, &krate)
}

fn word(v: &Verdict) -> &'static str {
    match v {
        Verdict::Unasked => "unasked",
        Verdict::NoSecond => NO_SECOND,
        Verdict::Open(_) => "open",
        Verdict::Contradictory => "contradictory",
        Verdict::NotFinished => "not finished",
        Verdict::CouldNotAsk(_) => "not asked",
        Verdict::OutOfReach => "out of reach",
    }
}

fn report(a: &Args, krate: &Crate) -> Result<(), String> {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    let mut rows = vec![];
    for f in &krate.functions {
        let excepted = matches!(f.verdict, Verdict::Open(_)) && f.exception.is_some();
        let w = if excepted { "open on purpose" } else { word(&f.verdict) };
        *count.entry(w).or_default() += 1;
        let detail = match &f.verdict {
            Verdict::Open(_) if excepted => f.exception.clone().unwrap(),
            Verdict::Open(_) if !f.has_ensures => "no ensures at all".into(),
            Verdict::Open(p) => p.join(", "),
            Verdict::CouldNotAsk(e) => e.clone(),
            _ => String::new(),
        };
        if f.verdict != Verdict::NoSecond && f.verdict != Verdict::OutOfReach {
            let t = if f.trusted { " [body not checked]" } else { "" };
            println!("{w}\t{}:{}\t{}{t}\t{detail}", f.file.display(), f.line, f.name);
        }
        let parts = if let Verdict::Open(p) = &f.verdict { p.clone() } else { vec![] };
        rows.push(json!({"function": f.name, "file": f.file, "line": f.line, "verdict": w, "open_parts": parts, "detail": detail, "body_not_checked": f.trusted, "has_ensures": f.has_ensures}));
    }
    for l in &krate.left_out {
        println!("not looked at\t{}:{}\t{}", l.file.display(), l.line, l.what);
    }
    let left: Vec<Value> = krate.left_out.iter().map(|l| json!({"file": l.file, "line": l.line, "what": l.what})).collect();
    let sum: Vec<String> = count
        .iter()
        .map(|(k, v)| {
            let unchecked = krate.functions.iter().filter(|f| f.trusted && f.verdict == Verdict::NoSecond).count();
            if *k == NO_SECOND && unchecked > 0 { format!("{v} {k} ({unchecked} of them: body not checked)") } else { format!("{v} {k}") }
        })
        .collect();
    println!("{} functions: {}", krate.functions.len(), sum.join(", "));
    println!("{LIMIT}");
    if let Some(p) = &a.json {
        let s = serde_json::to_string_pretty(&json!({"limit": LIMIT, "functions": rows, "not_looked_at": left})).map_err(|e| e.to_string())?;
        fs::write(p, s + "\n").map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}
