//! Runs the tool on functions whose verdict is written above them.
//! Needs Verus: set VERUS_GAP_VERUS to the binary, then `cargo test -- --ignored`.

use std::process::Command;
use verus_gap::Crate;

/// Asked for at run time: with a shared target folder the path from the build can be another copy.
fn fixtures() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("tests/fixtures")
}

/// (line of the function, expected text) for every `// expect:` comment.
fn expected(file: &str) -> Vec<(u64, String)> {
    let src = std::fs::read_to_string(fixtures().join(file)).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let mut out = vec![];
    for (i, l) in lines.iter().enumerate() {
        if let Some(e) = l.trim().strip_prefix("// expect: ") {
            let f = (i..lines.len()).find(|&j| lines[j].contains("fn ")).unwrap();
            out.push((f as u64 + 1, e.to_string()));
        }
    }
    out
}

#[test]
fn every_function_is_found_and_every_question_has_a_line() {
    let c = Crate::read(&fixtures(), "contracts.rs".as_ref()).unwrap();
    // The two functions of the trait implementation carry no comment.
    assert_eq!(c.functions.len(), expected("contracts.rs").len() + 2);
    let g = c.generate();
    assert_eq!(g.modules, ["inner::verus_gap", "verus_gap"].map(String::from).to_vec().into_iter().rev().collect::<Vec<_>>());
    let text = &g.files[std::path::Path::new("contracts.rs")];
    assert_eq!(text.matches("proof fn gap_same_").count() + text.matches("proof fn gap_possible_").count(), g.proofs);
    for ((file, line), origin) in &g.origins {
        let l = g.files[file].lines().nth(line - 1).unwrap();
        if matches!(origin, verus_gap::Origin::Part(..)) {
            assert!(l.contains("==") || l.contains("=~="), "line {line} compares nothing: {l}");
        }
    }
}

#[test]
#[ignore = "needs the Verus binary in VERUS_GAP_VERUS"]
fn the_report_matches_the_written_verdicts() {
    println!("fixtures: {}", fixtures().display());
    compare("contracts.rs");
    let mut folders: Vec<_> = std::fs::read_dir(fixtures()).unwrap().map(|e| e.unwrap()).filter(|e| e.path().is_dir()).collect();
    folders.sort_by_key(|e| e.path());
    assert!(folders.len() >= 4);
    for f in folders {
        compare(&format!("{}/lib.rs", f.file_name().to_str().unwrap()));
    }
}

fn compare(file: &str) {
    let verus = std::env::var("VERUS_GAP_VERUS").expect("VERUS_GAP_VERUS is not set");
    let tmp = std::env::temp_dir().join(format!("verus-gap-{}-{}", file.replace('/', "-"), std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let json = tmp.join("report.json");
    let out = Command::new(env!("CARGO_BIN_EXE_verus-gap"))
        .args(["--verus", &verus, "--lib", file])
        .arg("--root").arg(fixtures())
        .arg("--out").arg(tmp.join("generated"))
        .arg("--json").arg(&json)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("never proof that a contract is right"));
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
    let rows = v["functions"].as_array().unwrap();
    assert!(!expected(file).is_empty(), "{file} has no written verdict");
    for (line, want) in expected(file) {
        let row = rows.iter().find(|r| r["line"] == line).unwrap_or_else(|| panic!("line {line} is missing"));
        let parts: Vec<&str> = row["open_parts"].as_array().unwrap().iter().map(|p| p.as_str().unwrap()).collect();
        let got = match row["verdict"].as_str().unwrap() {
            "open" => format!("open {}", parts.join(", ")),
            other => other.to_string(),
        };
        assert_eq!(got, want, "{}", row["function"]);
    }
}

/// A Verus that says nothing must not turn into a clean report.
#[test]
fn no_answer_is_no_report() {
    let tmp = std::env::temp_dir().join(format!("verus-gap-silent-{}", std::process::id()));
    let out = Command::new(env!("CARGO_BIN_EXE_verus-gap"))
        .args(["--verus", "true", "--lib", "contracts.rs"])
        .arg("--root").arg(fixtures())
        .arg("--out").arg(&tmp)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
}

/// A module outside the root would be read there, and its generated copy written over it.
#[test]
fn a_module_outside_the_root_is_refused() {
    let tmp = std::env::temp_dir().join(format!("verus-gap-outside-{}", std::process::id()));
    let root = tmp.join("root");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(tmp.join("outside.rs"), "verus! { }").unwrap();
    std::fs::write(root.join("inside.rs"), "verus! { }").unwrap();
    let read = |module: &str| {
        std::fs::write(root.join("sub/lib.rs"), format!("#[path = {module:?}] mod m;")).unwrap();
        Crate::read(&root, "sub/lib.rs".as_ref()).map(|_| ())
    };
    assert_eq!(read("../inside.rs"), Ok(()));
    let absolute = tmp.join("outside.rs");
    for bad in ["../../outside.rs", "../../../../../../../../outside.rs", absolute.to_str().unwrap()] {
        let e = read(bad).expect_err(bad);
        assert!(e.contains("outside --root"), "{bad}: {e}");
    }
    for bad in ["../outside.rs", absolute.to_str().unwrap()] {
        let e = Crate::read(&root, bad.as_ref()).map(|_| ()).expect_err(bad);
        assert!(e.contains("outside --root"), "{bad}: {e}");
    }
    std::fs::remove_dir_all(&tmp).unwrap();
}

/// Writes the files into a new folder, reads them from `lib.rs` and returns the generated text of all files.
fn generated(name: &str, files: &[(&str, &str)]) -> Result<String, String> {
    let root = std::env::temp_dir().join(format!("verus-gap-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    for (f, text) in files {
        std::fs::write(root.join(f), text).unwrap();
    }
    let c = Crate::read(&root, "lib.rs".as_ref());
    std::fs::remove_dir_all(&root).unwrap();
    c.map(|c| c.generate().files.into_values().collect())
}

/// The tool looks types up by name. With the fields of the wrong type, an open field would go unasked.
#[test]
fn a_name_that_may_mean_two_types_is_compared_whole() {
    let whole = "(gap_r1 == gap_r2)";
    let field = "(gap_r1.x == gap_r2.x)";
    let pair = "pub struct Pair { pub x: u32 }";
    let f = "pub fn f() -> (r: Pair) ensures r.x == 1 { loop { } }";
    let one = generated("one", &[("lib.rs", &format!("verus! {{ {pair} {f} }}"))]).unwrap();
    assert!(one.contains(field) && !one.contains(whole), "{one}");
    for (name, lib) in [
        ("two-modules", format!("mod a {{ verus! {{ {pair} }} }} mod b {{ verus! {{ pub struct Pair {{ pub x: u32, pub y: u32 }} {f} }} }}")),
        ("outside-the-macro", format!("mod a {{ verus! {{ {pair} }} }} mod b {{ pub struct Pair {{ pub x: u32, pub y: u32 }} verus! {{ {f} }} }}")),
        ("imported", format!("mod a {{ verus! {{ {pair} }} }} mod b {{ use other::Pair; verus! {{ {f} }} }}")),
        ("renamed", format!("mod a {{ verus! {{ {pair} }} }} mod b {{ use other::{{Big as Pair}}; verus! {{ {f} }} }}")),
        ("alias", format!("mod a {{ verus! {{ {pair} }} }} mod b {{ verus! {{ pub type Pair = (u32, u32); {f} }} }}")),
        ("path", format!("verus! {{ {pair} {} }}", f.replace("r: Pair", "r: other::Pair"))),
        ("generic", format!("verus! {{ {pair} {} }}", f.replace("fn f()", "fn f<Pair>()"))),
    ] {
        let g = generated(name, &[("lib.rs", &lib)]).unwrap();
        assert!(g.contains(whole) && !g.contains(field), "{name}: {g}");
    }
    // A macro may have made `fixed::Vec`.
    let made = generated("made", &[("lib.rs", "verus! { pub mod fixed { bounded!(Vec); } pub fn f() -> (r: fixed::Vec<u8>) ensures r@.len() == 1 { loop { } } }")]).unwrap();
    assert!(made.contains(whole), "{made}");
    let vec = "pub fn f() -> (r: Vec<u32>) ensures r@.len() == 1 { loop { } }";
    let std_vec = generated("vec", &[("lib.rs", &format!("use std::vec::Vec; verus! {{ {vec} }}"))]).unwrap();
    assert!(std_vec.contains("(gap_vstd::view::View::view(&gap_r1) =~= gap_vstd::view::View::view(&gap_r2))"), "{std_vec}");
    let other_vec = generated("other-vec", &[("lib.rs", &format!("use heapless::Vec; verus! {{ {vec} }}"))]).unwrap();
    assert!(other_vec.contains(whole), "{other_vec}");
}

/// A type or trait that is compiled out must not stand in for the one that is used.
#[test]
fn compiled_out_types_are_not_used() {
    let g = generated("cfg", &[("lib.rs", "verus! { pub struct P { pub x: u32, pub y: u32 } #[cfg(test)] pub struct P { pub x: u32 } pub fn f() -> (r: P) ensures r.x == 1 { loop { } } }")]).unwrap();
    assert!(g.contains("(gap_r1.x == gap_r2.x)") && g.contains("(gap_r1.y == gap_r2.y)"), "{g}");
}

/// An existing folder is never written into: not the sources themselves, not a folder with a link in it.
#[test]
fn an_existing_out_folder_is_refused() {
    let root = std::env::temp_dir().join(format!("verus-gap-out-{}", std::process::id()));
    std::fs::create_dir_all(root.join("src")).unwrap();
    let text = "verus! { pub fn f() -> (r: u32) ensures r <= 1 { 1 } }";
    std::fs::write(root.join("src/lib.rs"), text).unwrap();
    // `out` is the root itself, a folder around it, or a link to nowhere.
    std::os::unix::fs::symlink(root.join("nowhere"), root.join("link")).unwrap();
    for out in ["src", ".", "link"] {
        let o = Command::new(env!("CARGO_BIN_EXE_verus-gap"))
            .args(["--verus", "/usr/bin/true", "--lib", "lib.rs"])
            .arg("--root").arg(root.join("src"))
            .arg("--out").arg(root.join(out))
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(2), "{out}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("exists already"), "{out}: {}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(std::fs::read_to_string(root.join("src/lib.rs")).unwrap(), text, "{out}");
    }
    std::fs::remove_dir_all(&root).unwrap();
}

/// Verus rejected an equality, but no compared part is on the line it names.
#[test]
fn a_rejected_question_without_a_part_stays_open() {
    use verus_gap::{Answers, Verdict};
    let label = |k: usize| format!("part {k}");
    let mut a = Answers::default();
    a.possible.insert(7);
    assert_eq!(a.verdict(7, label), Verdict::NoSecond);
    a.not_same.insert(7);
    assert_eq!(a.verdict(7, label), Verdict::Open(vec!["unknown part".into()]));
    a.open.entry(7).or_default().insert(2);
    assert_eq!(a.verdict(7, label), Verdict::Open(vec!["part 2".into()]));
    assert_eq!(a.verdict(8, label), Verdict::Contradictory);
    a.slow.insert(8);
    assert_eq!(a.verdict(8, label), Verdict::NotFinished);
}

/// `&mut` inside another type changes something that no question compares.
#[test]
fn a_hidden_mutable_reference_is_not_asked() {
    for lib in [
        "pub fn f(x: Option<&mut u32>) -> (r: u32) ensures r == 1 { 1 }",
        "pub struct W<'a> { pub to: &'a mut u32 } pub fn f(x: W) -> (r: u32) ensures r == 1 { 1 }",
        "pub fn f(x: *mut u32) -> (r: u32) ensures r == 1 { 1 }",
        "pub struct Reg { pub base: *mut u32 } pub fn f(x: &mut Reg) -> (r: u32) ensures r == 1 { 1 }",
        "pub struct Reg { pub base: *const u32 } impl Reg { pub fn f(&self) -> (r: u32) ensures r == 1 { 1 } }",
        "pub type M<'a> = &'a mut u32; pub fn f(x: M) -> (r: u32) ensures r == 1 { 1 }",
    ] {
        assert!(!generated("hidden", &[("lib.rs", &format!("verus! {{ {lib} }}"))]).unwrap().contains("gap_same"), "{lib}");
    }
}

/// Without `&mut` Verus reads the contract itself; the tool copies no clause.
#[test]
fn verus_reads_the_contract_itself() {
    let g = generated("itself", &[("lib.rs", "verus! { pub trait T<const N: u64> { fn get<A>(&self, a: A) -> (r: u64) requires N > 1234, ensures r <= N; } pub struct S { } impl T<10> for S { fn get<A>(&self, a: A) -> (r: u64) { 7 } } impl S { pub fn own(self) -> (r: u64) ensures r < 1234 { 7 } } pub fn free(x: u64) -> (r: u64) requires x < 1234, ensures r < 1234 { 7 } }")]).unwrap();
    for want in ["call_ensures(<Self as T < 10 >>::get::<A>, (gap_in_self, gap_in_a, ), gap_r1)", "call_requires(Self::own, (gap_in_self, ))", "call_ensures(super::free, (gap_in_x, ), gap_r2)"] {
        assert!(g.contains(want), "{want}: {g}");
    }
    assert!(!g[g.find("mod verus_gap").unwrap()..].contains("1234"), "{g}");
}

/// Of two versions of a function only one is compiled, and both questions would name that one.
#[test]
fn two_versions_of_a_function_are_not_asked() {
    let g = generated("versions", &[("lib.rs", "verus! { #[cfg(unix)] pub fn f() -> (r: u64) ensures r == 1 { 1 } #[cfg(windows)] pub fn f() -> (r: u64) ensures r < 5 { 1 } }")]).unwrap();
    assert!(!g.contains("gap_same"), "{g}");
}

/// With `--cfg`, other code would count than the tool reads.
#[test]
fn extra_cfg_is_refused() {
    let out = std::env::temp_dir().join(format!("verus-gap-cfg-{}", std::process::id()));
    let o = Command::new(env!("CARGO_BIN_EXE_verus-gap"))
        .args(["--verus", "/usr/bin/true", "--lib", "contracts.rs"])
        .arg("--root").arg(fixtures())
        .arg("--out").arg(&out)
        .args(["--", "--cfg", "strict"])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--cfg is not supported") && !out.exists());
}

/// Runs the tool on one function with a script in the place of Verus.
/// `$q` and `$p` are the lines of the two questions, `err <message> <line>` reports an error there.
#[cfg(unix)]
fn with_verus(name: &str, attribute: &str, script: &str) -> (Option<i32>, String) {
    use std::os::unix::fs::PermissionsExt;
    let tmp = std::env::temp_dir().join(format!("verus-gap-fake-{name}-{}", std::process::id()));
    std::fs::create_dir_all(tmp.join("src")).unwrap();
    std::fs::write(tmp.join("src/lib.rs"), format!("verus! {{ {attribute} pub fn f() -> (r: u32) ensures r == 1 {{ 1 }} }}")).unwrap();
    let head = "#!/bin/sh\nfor f; do :; done\nq=$(grep -n gap_same_0 \"$f\" | cut -d: -f1)\np=$(grep -n gap_possible_0 \"$f\" | cut -d: -f1)\n\
        err() { echo \"{\\\"level\\\":\\\"error\\\",\\\"message\\\":\\\"$1\\\",\\\"spans\\\":[{\\\"file_name\\\":\\\"$f\\\",\\\"line_start\\\":$2}]}\"; }\n";
    let fake = tmp.join("verus");
    std::fs::write(&fake, format!("{head}{script}\n")).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_verus-gap"))
        .args(["--lib", "lib.rs", "--verus"]).arg(&fake)
        .arg("--root").arg(tmp.join("src"))
        .arg("--out").arg(tmp.join("out"))
        .output()
        .unwrap();
    std::fs::remove_dir_all(&tmp).unwrap();
    (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// "No second outcome found" needs a real yes from Verus to the question that was asked.
#[cfg(unix)]
#[test]
fn only_a_yes_counts() {
    let no = "err 'postcondition not satisfied' $p";
    let yes = format!("{no}; echo 'verification results:: 1 verified, 1 errors'; exit 1");
    let (code, out) = with_verus("yes", "", &yes);
    assert!(code == Some(0) && out.contains("1 functions: 1 no second outcome found\n"), "{out}");
    let (_, out) = with_verus("trusted", "#[verifier::external_body]", &yes);
    assert!(out.contains("1 no second outcome found (1 of them: body not checked)"), "{out}");
    for (name, script, want, say) in [
        ("rejected", format!("{no}; err 'postcondition not satisfied' $q; echo 'verification results:: 0 verified, 2 errors'; exit 1"), 0, "1 open"),
        ("rejected-nowhere", format!("{no}; err 'postcondition not satisfied' 1; echo 'verification results:: 0 verified, 2 errors'; exit 1"), 2, "1 of them placed"),
        ("time-limit", format!("{no}; err 'Resource limit (rlimit) exceeded' $q; echo 'verification results:: 0 verified, 2 errors'; exit 1"), 0, "1 not finished"),
        ("crash", format!("{no}; echo 'verification results:: 1 verified, 1 errors'; kill -9 $$"), 2, "did not end by itself"),
        ("crash-early", "exit 101".to_string(), 2, "no answer"),
        ("fewer", format!("{no}; echo 'verification results:: 0 verified, 1 errors'; exit 1"), 2, "2 proofs written"),
        ("empty", "exit 0".to_string(), 2, "no answer"),
        ("refused", "[ -n \"$q\" ] && { err 'cannot find value' $q; exit 1; }; exit 0".to_string(), 0, "1 not asked"),
    ] {
        let (code, out) = with_verus(name, "", &script);
        assert!(code == Some(want) && out.contains(say) && !out.contains("1 no second outcome found"), "{name}: {code:?} {out}");
    }
}

/// For `&mut` arguments clauses are copied, so every form in them must be on the list.
#[test]
fn a_clause_with_an_unknown_form_is_not_copied() {
    let ask = |args: &str, clause: &str| generated("copied", &[("lib.rs", &format!("verus! {{ pub mod m {{ pub fn f({args}) -> (r: u64) ensures {clause} {{ loop {{ }} }} }} }}"))]).unwrap();
    for bad in [
        "({ let r: u64 = 5; r == 5 })", "({ let r = 5u64; r == 5 })", "(|r: u64| r == 5)(5)", "forall|r: int| r == r", "({ let x: int = 3; x == 3 })",
        "match o { Some(r) => r == 5, None => true }", "o matches Some(r) ==> r == 5", "r <= super::LIMIT", "r <= self::LIMIT", "seq![r] == seq![5]",
        "({ let gap_in_x_post1 = 3; true })", "({ let P { r } = p; r == 5 })", "p == (P { r, s: 1 })", "r == (const { 5 })", "r == p.f(\"a\nb\")",
    ] {
        assert!(!ask("x: &mut u64, p: u64, o: Option<u64>", bad).contains("gap_same"), "{bad}");
    }
    for (good, copy) in [
        ("*x == *old(x) + r, r < LIMIT", "* gap_in_x_post1 == * gap_in_x_pre + gap_r1 , gap_r1 < LIMIT"),
        ("r > 1 ==> p > 1 ==> *x < 100", "gap_r1 > 1 == > (gap_in_p > 1 == > * gap_in_x_post1 < 100 )"),
        ("*x == 1, !(r > 1 ==> p > 1 ==> p < 100) ==> p > 7 ==> p > 8", "== > (gap_in_p > 7 == > gap_in_p > 8 )"),
        ("*x == 1, forall|k: int| #[trigger] p.at(k) == r", "# [trigger ] gap_in_p . at (k ) == gap_r1"),
        ("forall|k: int| 0 <= k < 5 ==> k.r(r) == p.r", "k . r (gap_r1 ) == gap_in_p . r"),
        ("p == (P { r: 1, s: r })", "P { r : 1 , s : gap_r1 }"),
        ("match o { Some(v) => r == v, None => r == 0 }", "Some (v ) = > gap_r1 == v"),
    ] {
        let g = ask("x: &mut u64, p: u64, o: Option<u64>", good);
        assert!(g.replace("=>", "= >").contains(copy), "{good}: {g}");
    }
    // A trait's clauses are written for another place.
    let g = generated("trait-mut", &[("lib.rs", "verus! { pub trait T { fn f(&mut self) ensures true; } pub struct S { } impl T for S { fn f(&mut self) { } } }")]).unwrap();
    assert!(!g.contains("gap_same"), "{g}");
}

/// The questions stand one module below the function, so `super` and `self` need one step more.
#[test]
fn relative_paths_keep_their_meaning() {
    let g = generated("super", &[("lib.rs", "verus! { pub mod b { pub struct P { pub x: u64 } pub fn get(p: self::P) -> (r: super::Q) { loop { } } } }")]).unwrap();
    for want in ["gap_in_p: super :: P", "gap_r1: super :: super :: Q"] {
        assert!(g.contains(want), "{want}: {g}");
    }
}

/// An input by value may be a `&mut` under another name; only a type the tool can see into is asked about.
#[test]
fn an_input_the_tool_cannot_see_into_is_not_asked() {
    let f = "pub fn f(x: Slot<'_>) -> (r: u64) ensures r == 1 { 1 }";
    for lib in [
        format!("pub type Slot<'a> = &'a mut u64; verus! {{ {f} }}"),
        format!("make_slot!(); verus! {{ {f} }}"),
        format!("mod a {{ verus! {{ pub type Slot<'a> = &'a u64; }} }} verus! {{ pub type Slot<'a> = &'a mut u64; {f} }}"),
        format!("verus! {{ #[verifier::external_body] pub struct Slot<'a> {{ inner: &'a mut u64 }} {f} }}"),
        format!("verus! {{ pub enum Slot<'a> {{ A(&'a mut u64), B }} {f} }}"),
    ] {
        assert!(!generated("slot", &[("lib.rs", &lib)]).unwrap().contains("gap_same"), "{lib}");
    }
    for ok in ["pub fn f<T>(x: T, y: &u8, z: Option<Vec<T>>, a: [u8; 3], b: (int, bool)) -> (r: u64) ensures r == 1 { 1 }",
        "pub enum E<K> { A(K), B { n: Vec<E<K>> } } pub fn f(x: E<u32>) -> (r: u64) ensures r == 1 { 1 }"] {
        assert!(generated("seen", &[("lib.rs", &format!("verus! {{ {ok} }}"))]).unwrap().contains("gap_same"), "{ok}");
    }
}

/// The parser counts from behind a byte order mark or a `#!` line.
#[test]
fn text_is_cut_at_the_right_place() {
    for head in ["\u{feff}", "#!/usr/bin/env run\n", "\u{feff}#!/usr/bin/env run\n", "// äöü\n"] {
        let g = generated("bom", &[("lib.rs", &format!("{head}verus! {{ pub fn get(x: &mut u64) -> (r: u64) ensures r < 1000 {{ 7 }}\n\n\n\n }}"))]).unwrap();
        assert!(g.contains("gap_r1 < 1000,"), "{g}");
    }
}

/// A check in the copy of a module that is compiled out would confirm nothing.
#[test]
fn a_module_with_two_versions_is_not_asked() {
    let g = generated("twice", &[("lib.rs", "#[cfg(windows)] mod p { verus! { } } #[cfg(unix)] mod p { verus! { pub struct P { pub x: u32 } pub fn f() -> (r: P) ensures r.x == 5 { loop { } } } }")]).unwrap();
    assert!(!g.contains("gap_same"), "{g}");
}

/// What the tool leaves out is named, so that nobody takes silence for an answer.
#[test]
fn what_is_left_out_is_listed() {
    let root = std::env::temp_dir().join(format!("verus-gap-left-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("lib.rs"), "make!();\n#[verus_spec(ensures true)] fn a() { }\nverus! {\npub trait T { fn d(&self) -> (r: u32) ensures r < 5 { 1 } }\npub assume_specification[ other::f ](x: u32) -> (r: u32) ensures r < 9;\nexec const C: u32 ensures C < 9 { 3 }\n/// Talks to the external bus.\nimpl S { pub fn bus(&self) -> (r: u32) { 1 }\nmore!();\n#[verus_spec(ensures true)] pub fn at(&self) { }\npub exec const D: u32 ensures D < 9 { 3 }\n}\nexec static E: u32 ensures E < 9 { 3 }\n#[verifier::external] impl S {\npub fn ext(&self) { } }\n#[cfg(any(unix, feature = \"x\"))] pub fn kept() -> (r: u32) { 1 }\n#[cfg(all(unix, test))] pub fn gone() -> (r: u32) { 1 }\n}").unwrap();
    let c = Crate::read(&root, "lib.rs".as_ref()).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(c.left_out.iter().map(|l| l.line).collect::<Vec<_>>(), [1, 2, 4, 5, 6, 9, 10, 11, 13, 15]);
    assert_eq!(c.functions.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["S::bus", "S::at", "kept"]);
}

/// Whether this function exists depends on the machine; another one of that name may answer.
#[test]
fn a_function_that_may_not_exist_is_not_asked() {
    let f = "pub fn f() -> (r: usize) ensures r > 0 { 1 }";
    for lib in [
        format!("pub mod g {{ verus! {{ pub fn f() -> (r: usize) {{ 1 }} }} }} pub use g::*; verus! {{ #[cfg(target_arch = \"x86_64\")] {f} }}"),
        format!("verus! {{ pub struct S {{ }} #[cfg(unix)] impl S {{ {f} }} }}"),
        format!("verus! {{ #[cfg(verus_strict)] {f} }}"),
        format!("verus! {{ #[cfg_attr(unix, cfg(windows))] {f} }}"),
        format!("#[cfg(unix)] mod m {{ verus! {{ {f} }} }}"),
        format!("#[cfg(unix)] mod m {{ mod n {{ verus! {{ {f} }} }} }}"),
        format!("#[cfg(unix)] verus! {{ {f} }}"),
    ] {
        let g = generated("machine", &[("lib.rs", &lib)]).unwrap();
        assert_eq!(g.matches("gap_same").count(), usize::from(lib.contains("mod g ")), "{lib}: {g}");
    }
    for lib in [format!("verus! {{ #[cfg(verus_keep_ghost)] {f} }}"), format!("verus! {{ #[cfg(not(any(test, kani, feature = \"x\")))] {f} }}")] {
        assert!(generated("sure", &[("lib.rs", &lib)]).unwrap().contains("super::f"), "{lib}");
    }
}

/// `a@` would take a `view` of the crate itself, which may say less than vstd's.
#[test]
fn the_view_is_the_one_of_vstd() {
    let g = generated("own-view", &[("lib.rs", "verus! { pub struct P { pub a: [u8; 2], pub s: String } pub fn f(v: &mut Vec<[u8; 2]>) -> (r: P) { loop { } } }")]).unwrap();
    let q = &g[g.find("mod verus_gap").unwrap()..];
    assert!(!q.contains('@') && q.contains("gap_vstd::view::View::view(&gap_r1.a)"), "{q}");
}

/// Memory behind a pointer type can change through any reference.
#[test]
fn a_type_the_tool_cannot_see_into_is_not_asked_behind_a_reference_either() {
    let regs = "#[verifier::external_body] pub struct Regs { base: NonNull<u32> }";
    for lib in [
        format!("{regs} impl Regs {{ pub fn f(&self) -> (r: bool) ensures r {{ true }} }}"),
        format!("{regs} impl Regs {{ pub fn f(&mut self) -> (r: bool) ensures r {{ true }} }}"),
        "pub fn f(x: &Unknown) -> (r: bool) ensures r { true }".into(),
        "pub fn f<W: Sink>(w: W) -> (r: bool) ensures r { true }".into(),
        "pub fn f<W: Copy + Sink>(w: &W) -> (r: bool) ensures r { true }".into(),
        "pub fn f<W>(w: &mut W) -> (r: bool) where W: Sink ensures r { true }".into(),
        "pub fn f<W>(w: W) -> (r: bool) where Option<W>: Sink ensures r { true }".into(),
        "pub fn f<F: FnOnce(u8)>(w: F) -> (r: bool) ensures r { true }".into(),
        "pub trait Clone { } pub fn f<W: Clone>(w: W) -> (r: bool) ensures r { true }".into(),
        "pub struct E<W> { w: W } impl<W: Sink> E<W> { pub fn f(self) -> (r: bool) ensures r { true } }".into(),
        "pub fn f<W: Sink>(w: Option<W>) -> (r: bool) ensures r { true }".into(),
        "pub struct Uart; impl Uart { pub fn put(&mut self, c: u8) { } }".into(),
    ] {
        assert!(!generated("behind", &[("lib.rs", &format!("verus! {{ {lib} }}"))]).unwrap().contains("gap_same"), "{lib}");
    }
    for lib in ["pub fn f<W>(w: W) -> (r: bool) ensures r { true }", "pub fn f<W: Copy>(w: W) -> (r: bool) ensures r { true }", "pub fn f<W>(w: Vec<W>) -> (r: bool) where W: Clone + Copy ensures r { true }", "pub fn f<W>(w: &W) -> (r: bool) ensures r { true }"] {
        assert!(generated("copy", &[("lib.rs", &format!("verus! {{ {lib} }}"))]).unwrap().contains("gap_same"), "{lib}");
    }
}

/// A bound may stand on the method, on the implementation, or on another parameter.
#[test]
fn a_bound_counts_wherever_it_stands() {
    let bus = "pub trait Bus { fn write(&self, v: u32); } pub struct D<B> { pub bus: B }";
    for f in [
        "impl<B> D<B> { pub fn f(&self) -> (r: bool) where B: Bus ensures r { true } }",
        "impl<B> D<B> { pub fn f(&self) -> (r: bool) where Self: Stop ensures r { true } }",
        "impl<B> D<B> { pub fn f<H: Handler<B>>(&self) -> (r: bool) ensures r { true } }",
        "impl<B> D<B> where D<B>: Stop { pub fn f(&self) -> (r: bool) ensures r { true } }",
    ] {
        assert!(!generated("bound", &[("lib.rs", &format!("verus! {{ {bus} {f} }}"))]).unwrap().contains("gap_same"), "{f}");
    }
}

/// `x@` on `&T` can reach another method than on `&mut T`, so the copy names the value itself.
#[test]
fn a_copied_clause_calls_the_same_method() {
    let q = |clause: &str| generated("method", &[("lib.rs", &format!("verus! {{ pub fn f(x: &mut Vec<u8>) ensures {clause} {{ }} }}"))]).unwrap();
    let g = q("x@ == old(x)@, x.len() == old(x).len(), *x == *old(x), same(x), x.a == 1, x == old(x), x[0] == old(x)[0], x->a == 1");
    for want in ["(*gap_in_x_post1)@==(*gap_in_x_pre)@", "(*gap_in_x_post1).len()==(*gap_in_x_pre).len()", "*gap_in_x_post1==*gap_in_x_pre", "same(gap_in_x_post1)", "(*gap_in_x_post1)[0]==(*gap_in_x_pre)[0]", "(*gap_in_x_post1)->a"] {
        assert!(g.replace(' ', "").contains(want), "{want}: {g}");
    }
    for bad in ["(x)@ == old(x)@", "({ let y = x; y@ }) == old(x)@", "(match x { y => y@ }) == old(x)@", "(if true { x } else { x })@ == x@", "f(&x)", "(old(x))@ == x@", "x matches y ==> y@ == x@", "x + 1 == 2", "x < old(x)", "x =~= old(x)", "-x == 1"] {
        assert!(!q(bad).contains("gap_same"), "{bad}");
    }
}

/// `Uart` alone means `Uart<Regs>`.
#[test]
fn defaults_of_type_parameters_are_looked_at() {
    let regs = "#[verifier::external_body] pub struct Regs { base: NonNull<u32> }";
    for t in ["pub struct U<R = Regs> { r: R }", "pub enum U<R = Regs> { A(R) }", "pub struct V<R> { r: R } pub type U<R = Regs> = V<R>;"] {
        let g = generated("default", &[("lib.rs", &format!("verus! {{ {regs} {t} pub fn f(x: &U) -> (r: bool) ensures r {{ true }} }}"))]).unwrap();
        assert!(!g.contains("gap_same"), "{t}");
    }
}

/// A constant is known only where a type takes a constant.
#[test]
fn a_constant_does_not_stand_in_for_a_type() {
    let q = |lib: &str| generated("constant", &[("lib.rs", &format!("make!(UART); pub mod m {{ verus! {{ pub const UART: usize = 5; }} }} verus! {{ pub struct B<T, const N: usize> {{ pub a: [T; N] }} {lib} }}"))]).unwrap();
    assert!(!q("pub fn f(x: &UART) -> (r: bool) ensures r { true }").contains("gap_same"));
    assert!(!q("pub fn f(x: &B<UART, 3>) -> (r: bool) ensures r { true }").contains("gap_same"));
    assert!(q("pub fn f(x: &B<u8, UART>) -> (r: bool) ensures r { true }").contains("gap_same"));
}

/// The compiler confirms the traits in bounds and the plain types as well.
#[test]
fn well_known_names_are_confirmed() {
    let g = generated("known", &[("lib.rs", "channel!(Debug); verus! { pub fn f<D: Debug>(d: &D, b: u8) -> (r: bool) ensures r { true } }")]).unwrap();
    assert!(g.contains("use core::fmt::Debug") && g.contains("use core::primitive::u8"), "{g}");
}
