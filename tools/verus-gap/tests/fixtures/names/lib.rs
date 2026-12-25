#![allow(unused_imports)]
use vstd::prelude::*;

macro_rules! two_fields { () => { verus! { pub struct Pair { pub x: u32, pub y: u32 } } } }

mod a {
    use vstd::prelude::*;
    verus! {
    pub struct Pair { pub x: u32 }
    pub struct PCell<T> { pub x: T }
    pub struct Gen<T> { pub t: T, pub l: Vec<T> }
    #[cfg(not(feature = "small"))]
    pub struct Cut { pub x: u32, #[cfg(gap_never)] pub y: u32 }
    }
}

mod by_macro {
    use vstd::prelude::*;
    two_fields!();
    verus! {
    // The text shows only `a::Pair`, with one field.
    // expect: not asked
    pub fn half(n: u32) -> (r: Pair) ensures r.x == n { Pair { x: n, y: 0 } }
    }
}

mod by_glob {
    use vstd::prelude::*;
    use vstd::cell::pcell::*;
    verus! {
    // expect: not asked
    #[verifier::external_body]
    pub fn cell(c: PCell<u32>) -> (r: u32) ensures r == 1 { 1 }
    }
}

mod by_local_glob {
    use vstd::prelude::*;
    use crate::a::*;
    verus! {
    // expect: no second outcome found
    pub fn one(n: u32) -> (r: Pair) ensures r.x == n { Pair { x: n } }
    // expect: open result.l
    pub fn gen(n: u8) -> (r: Gen<u8>) ensures r.t == n { Gen { t: n, l: Vec::new() } }
    // A field the tool thinks is there but isn't.
    // expect: not asked
    pub fn cut(n: u32) -> (r: Cut) ensures r.x == n { Cut { x: n } }
    }
}
