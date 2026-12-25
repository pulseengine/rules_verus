//! Contracts with two outcomes that an earlier version of the tool called "exact".

use vstd::prelude::*;

/// A function that exists on one machine only; on another its name means the general one.
pub mod general {
    use vstd::prelude::*;
    verus! {
    // expect: no second outcome found
    pub fn page_size() -> (r: usize) ensures r == 4096 { 4096 }
    }
}
pub mod machine {
    use vstd::prelude::*;
    pub use crate::general::*;
    verus! {
    #[cfg(target_os = "none")]
    // expect: not asked
    pub fn page_size() -> (r: usize) ensures r > 0 { 4096 }

    pub struct Buf<T> { pub a: T }
    #[cfg(target_os = "none")]
    impl<T: Copy> Buf<T> {
        // expect: not asked
        pub fn lanes(&self) -> (r: usize) ensures r >= 1 { 4 }
    }
    #[cfg(not(target_os = "none"))]
    impl<T> Buf<T> {
        // expect: not asked
        pub fn lanes(&self) -> (r: usize) ensures r == 1 { 1 }
    }
    }
}

/// A `view` of this crate that says less than the one of vstd.
pub mod own_view {
    use vstd::prelude::*;
    verus! {
    pub trait Value: Sized { spec fn view(self) -> nat; }
    impl Value for [u64; 2] { open spec fn view(self) -> nat { self[0] as nat } }
    // expect: open result
    pub fn from_u64(x: u64) -> (r: [u64; 2]) ensures r@ == x as nat { [x, 0] }
    }
}

/// Memory behind a pointer type.
pub mod pointer {
    use core::ptr::NonNull;
    use vstd::prelude::*;
    verus! {
    #[verifier::external_body]
    pub struct Regs { base: NonNull<u32> }
    impl Regs {
        #[verifier::external_body]
        // expect: not asked
        pub fn write(&self, at: usize, v: u32) -> (r: bool) ensures r == (at < 64) {
            if at < 64 { unsafe { self.base.as_ptr().add(at).write_volatile(v) }; true } else { false }
        }
    }
    }
}

/// A type parameter that may stand for a `&mut`.
pub mod parameter {
    use vstd::prelude::*;
    verus! {
    pub trait Sink: Sized { fn put(&mut self, b: u8); }
    #[verifier::external_body]
    // expect: not asked
    pub fn write_all<W: Sink>(w: W, data: &[u8]) -> (r: usize) ensures r == data@.len() {
        let mut w = w;
        for b in data { w.put(*b); }
        data.len()
    }
    // expect: no second outcome found
    pub fn count<W: Copy>(w: W, data: &[u8]) -> (r: usize) ensures r == data@.len() { data.len() }
    }
}

/// Arrays inside the elements of an array.
pub mod nested {
    use vstd::prelude::*;
    verus! {
    #[derive(Clone, Copy)]
    pub struct Command { pub code: u8, pub args: [u8; 2] }
    pub struct Table { pub commands: [Command; 2], pub count: u32 }
    impl Table {
        #[verifier::external_body]
        // expect: open self afterwards.commands
        pub fn clear(&mut self) ensures self.count == 0 { self.count = 0; }
        #[verifier::external_body]
        // expect: no second outcome found
        pub fn first(&self) -> (r: Command) ensures r == self.commands@[0] { self.commands[0] }
    }
    }
}
