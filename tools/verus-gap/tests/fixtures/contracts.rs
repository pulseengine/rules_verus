use vstd::prelude::*;

verus! {

pub const N: usize = 4;

#[derive(Clone, Copy)]
pub struct Slot { pub id: u32, pub on: bool }

pub struct Table { pub slots: [Slot; N], pub count: u32, pub log: Vec<u8> }

pub struct Pair { pub a: [u8; 2], pub b: Option<[u8; 2]> }

pub trait Level {
    spec fn lv(&self) -> int;
    fn level(&self) -> (r: u32) requires self.lv() < 10, ensures r == self.lv();
    fn guess(&self) -> (r: u32) requires self.lv() < 10, ensures r >= self.lv();
}

impl Level for Slot {
    closed spec fn lv(&self) -> int { self.id as int }
    fn level(&self) -> (r: u32) { self.id }
    fn guess(&self) -> (r: u32) { self.id }
}

// expect: no second outcome found
pub fn exact(x: u32) -> (r: u32) requires x < 100, ensures r == x + 1 { x + 1 }

// expect: open result
pub fn too_weak(x: u32) -> (r: u32) requires x < 100, ensures r >= x { x + 1 }

// expect: open result
pub fn no_contract(x: u32) -> u32 { if x > 7 { 7 } else { x } }

// expect: no second outcome found
pub fn list() -> (r: Vec<u8>) ensures r@ == seq![1u8] { let mut v = Vec::new(); v.push(1); assert(v@ =~= seq![1u8]); v }

// expect: no second outcome found
pub fn pair() -> (r: Pair) ensures r.a@ == seq![1u8, 2u8], r.b is None { let a = [1u8, 2u8]; assert(a@ =~= seq![1u8, 2u8]); Pair { a, b: None } }

// expect: open result.b
pub fn pair_half() -> (r: Pair) ensures r.a@ == seq![1u8, 2u8] { let a = [1u8, 2u8]; assert(a@ =~= seq![1u8, 2u8]); Pair { a, b: None } }

// expect: contradictory
#[verifier::external_body]
pub fn impossible(x: u32) -> (r: u32) ensures r == x, r == x + 1 { x }

// The bound name r is the same as the result's name.
// expect: no second outcome found
pub fn same_name(x: u32) -> (r: u32) ensures r == x, forall|k: int, r: int| #![trigger k + r] k + r == r + k { x }

// expect: out of reach
pub fn nothing(x: u32) { }

// verus-gap: open because the caller only needs an upper bound
// expect: open on purpose
pub fn bound(x: u32) -> (r: u32) ensures r <= 50 { 50 }

// expect: no second outcome found
pub fn returns_clause(x: u32) -> u32 requires x < 9 returns (x + 1) as u32 { x + 1 }

// expect: no second outcome found
pub fn shorthand(id: u32, on: bool) -> (r: Slot) ensures r == (Slot { id, on }) { Slot { id, on } }

// expect: no second outcome found
pub fn name_r1(r1: u32) -> (r: u32) ensures r == r1 { r1 }

// expect: open result: value in Err
pub fn error_code(x: u32) -> (r: Result<u32, i32>) ensures x < 5 ==> r == Ok::<u32, i32>(x), x >= 5 ==> r is Err { if x < 5 { Ok(x) } else { Err(-1) } }

// expect: open result: Some or None
pub fn maybe(x: u32) -> (r: Option<u32>) ensures r is Some ==> r->0 == x { Some(x) }

impl Table {
    // expect: open self afterwards.slots, self afterwards.log
    pub fn bump(&mut self) -> (r: u32) requires old(self).count < 10, ensures r == old(self).count, self.count == old(self).count + 1
    { let r = self.count; self.count = r + 1; r }

    // expect: no second outcome found
    pub fn set(&mut self, i: usize, s: Slot) requires i < N,
        ensures self.count == old(self).count, self.log == old(self).log, self.slots@ == old(self).slots@.update(i as int, s)
    { self.slots[i] = s; }

    // expect: open self afterwards.count
    pub fn set_loose(&mut self, i: usize, s: Slot) requires i < N,
        ensures self.log@ == old(self).log@, forall|k: int| 0 <= k < N ==> self.slots[k] == (if k == i { s } else { old(self).slots[k] })
    { self.slots[i] = s; }

    // expect: no second outcome found
    pub fn whole(&mut self) ensures *self == (Table { count: 0, ..*old(self) }) { self.count = 0; }
}

pub mod inner {
    use super::*;
    // expect: open result
    pub fn deep(x: u32) -> (r: u32) ensures r <= x { x }
}

}
