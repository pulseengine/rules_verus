//! More contracts with two outcomes that an earlier version of the tool missed.

use vstd::prelude::*;

/// The bound that lets `B` change something stands on the method.
pub mod bound {
    use vstd::prelude::*;
    verus! {
    pub trait Bus { fn write(&self, at: u32, v: u32); }
    pub struct Driver<B> { pub bus: B, pub base: u32 }
    impl<B> Driver<B> {
        // expect: not asked
        pub fn set_duty(&self, percent: u32) -> (ok: bool)
            where B: Bus
            ensures ok == (percent <= 100)
        { if percent <= 100 { self.bus.write(self.base, percent); true } else { false } }
        // expect: no second outcome found
        pub fn base(&self) -> (r: u32) ensures r == self.base { self.base }
    }
    }
}

/// `x@` on `&mut T` means the view of this crate, on `&T` the one of vstd.
pub mod receiver {
    use vstd::prelude::*;
    verus! {
    pub trait Low: Sized { spec fn view(self) -> nat; }
    impl Low for [u64; 2] { open spec fn view(self) -> nat { self[0] as nat } }
    #[verifier::external_body]
    // expect: open x afterwards
    pub fn touch(x: &mut [u64; 2]) ensures x@ == old(x)@ { x[1] = 7; }

    pub struct Sum { pub sum: u64, pub spare: u64 }
    impl View for Sum { type V = (u64, u64); open spec fn view(&self) -> (u64, u64) { (self.sum, self.spare) } }
    impl Sum {
        pub open spec fn view(self) -> nat { self.sum as nat }
        #[verifier::external_body]
        // expect: open self afterwards.spare
        pub fn touch(&mut self) ensures self@ == old(self)@ { self.spare = 7; }
    }

    pub trait Units: Sized { spec fn len(self) -> nat; }
    impl Units for Vec<u8> { open spec fn len(self) -> nat { self@.len() / 4 } }
    #[verifier::external_body]
    // expect: open x afterwards
    pub fn pad(x: &mut Vec<u8>) ensures x.len() == old(x).len(), forall|i: int| 0 <= i < x@.len() ==> x@[i] == 0 { }

    pub struct Pair { pub a: u64, pub b: u64 }
    pub trait Coarse: Sized { spec fn spec_index(self, i: int) -> nat; }
    impl Coarse for Pair { open spec fn spec_index(self, i: int) -> nat { self.a as nat } }
    impl Pair { pub open spec fn spec_index(&self, i: int) -> u64 { if i == 0 { self.a } else { self.b } } }
    #[verifier::external_body]
    // expect: open x afterwards.b
    pub fn set(x: &mut Pair) ensures x[0] == old(x)[0], x[1] == old(x)[1] { x.b = 7; }
    }
}

/// `Uart` alone means `Uart<Regs>`.
pub mod default {
    use core::ptr::NonNull;
    use vstd::prelude::*;
    verus! {
    #[verifier::external_body]
    pub struct Regs { base: NonNull<u32> }
    #[verifier::external_body]
    #[verifier::reject_recursive_types(R)]
    pub struct Uart<R = Regs> { regs: R }
    impl Uart {
        #[verifier::external_body]
        // expect: not asked
        pub fn write(&self, at: usize, v: u32) -> (r: bool) ensures r == (at < 64) {
            if at < 64 { unsafe { self.regs.base.as_ptr().add(at).write_volatile(v) }; true } else { false }
        }
    }
    }
}

/// A constant with the name of a type that a macro makes.
macro_rules! peripheral { ($n:ident) => { verus! {
    #[allow(non_camel_case_types)]
    #[verifier::external_body]
    pub struct $n { regs: core::ptr::NonNull<u32> }
} } }
pub mod irq {
    use vstd::prelude::*;
    verus! { pub const UART0: u32 = 5; }
}
pub mod constant {
    use vstd::prelude::*;
    peripheral!(UART0);
    verus! {
    #[verifier::external_body]
    // expect: not asked
    pub fn send(u: &UART0, b: u8) -> (ok: bool) ensures ok
    { unsafe { u.regs.as_ptr().write_volatile(b as u32) }; true }
    }
}

/// A macro gives a well-known trait name another meaning.
macro_rules! channel { ($n:ident) => { verus! { pub trait $n { fn line(&self, b: u8); } } } }
pub mod trait_name {
    use vstd::prelude::*;
    channel!(Debug);
    verus! {
    // expect: not asked
    pub fn log<D: Debug>(d: &D, b: u8) -> (ok: bool) ensures ok { d.line(b); true }
    }
}
