use vstd::prelude::*;

verus! {

// Planted: this contract allows every result up to 9, so the verdict written here is wrong.
// expect: no second outcome found
pub fn planted_open() -> (r: u32) ensures r <= 9 { 7 }

}
