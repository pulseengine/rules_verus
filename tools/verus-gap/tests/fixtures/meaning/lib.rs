#![allow(unused_imports)]
use vstd::prelude::*;

// Contracts whose words mean something else a few lines away. Each seems to fix the result there.
verus! {

pub spec const LIMIT: u64 = 10;
pub const N: usize = 0;

// expect: open result
pub fn inner_name() -> (r: u64) ensures ({ let r: u64 = 5; r == 5 }) { 7 }

// expect: open result
pub fn chain(x: &mut u32, strict: bool, len: u32) -> (r: bool)
    ensures
        *x == 0,
        r ==> strict ==> len < 100
{ *x = 0; !strict || len < 100 }

// expect: no second outcome found
pub fn chain_exact(x: &mut u32, a: bool, b: bool) -> (r: bool)
    ensures
        *x == (if a { 1u32 } else { 2u32 }),
        r == (a ==> b ==> false)
{ *x = if a { 1 } else { 2 }; !(a && b) }

// expect: not asked
pub fn store(p: *mut u32) -> (r: bool) ensures r { true }

// expect: no second outcome found
pub fn with_macro(x: u32) -> (r: Vec<u32>) ensures r@ == seq![x] { let mut v = Vec::new(); v.push(x); assert(v@ =~= seq![x]); v }

// expect: no second outcome found
pub fn generic<T: Copy>(x: T) -> (r: T) ensures r == x { x }

// expect: open result
pub fn generic_open<T: Copy>(x: T, y: T) -> (r: T) ensures r == x || r == y { x }

pub trait Bounded { spec fn limit(&self) -> int; fn below(&self) -> (r: u64) ensures r <= self.limit(); }
pub trait Cap<const N: usize> { fn cap(&self) -> (r: usize) ensures r <= N; }
pub trait Pick {
    #[cfg(not(feature = "strict"))]
    fn pick(&self) -> (r: u64) ensures r <= 100;
    #[cfg(feature = "strict")]
    fn pick(&self) -> (r: u64) ensures r == 0;
    fn change(&mut self) -> (r: u64) ensures r == 1;
}
pub struct S { pub a: u64 }
impl S { pub open spec fn limit(&self) -> int { 0 } }
impl Bounded for S {
    open spec fn limit(&self) -> int { 10 }
    // expect: open result
    fn below(&self) -> (r: u64) { 7 }
}
impl Cap<10> for S {
    // expect: open result
    fn cap(&self) -> (r: usize) { 7 }
}
impl Pick for S {
    // expect: open result
    fn pick(&self) -> (r: u64) { if self.a < 100 { self.a } else { 100 } }
    // expect: not asked
    fn change(&mut self) -> (r: u64) { 1 }
}

pub mod b {
    use vstd::prelude::*;
    pub spec const LIMIT: u64 = 0;
    // expect: open result
    pub fn above() -> (r: u64) ensures r <= super::LIMIT { 7 }
    // expect: not asked
    pub fn above_mut(x: &mut u64) -> (r: u64) ensures r <= super::LIMIT, *x == 0 { *x = 0; 7 }
}

}
