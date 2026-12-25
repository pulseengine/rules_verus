<div align="center">

# rules_verus

<sup>Bazel rules for Verus Rust verification</sup>

&nbsp;

![Bazel](https://img.shields.io/badge/Bazel-43A047?style=flat-square&logo=bazel&logoColor=white&labelColor=1a1b27)
![Formally Verified](https://img.shields.io/badge/Formally_Verified-00C853?style=flat-square&logoColor=white&labelColor=1a1b27)
![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue?style=flat-square&labelColor=1a1b27)

</div>

&nbsp;

Bazel rules for [Verus](https://github.com/verus-lang/verus) SMT-backed Rust verification. Downloads pre-built Verus release binaries from GitHub with hermetic toolchain support.

> [!NOTE]
> Part of the PulseEngine toolchain. Provides Verus verification infrastructure used across PulseEngine for Rust correctness proofs.

## Quick Start

### 1. Add to MODULE.bazel

```starlark
bazel_dep(name = "rules_verus", version = "0.1.0")

git_override(
    module_name = "rules_verus",
    remote = "https://github.com/pulseengine/rules_verus.git",
    commit = "<latest-commit>",
)

# Configure Verus toolchain — automatically downloads Verus binaries
# AND the matching Rust sysroot (no host rustup or rules_rust toolchain needed)
verus = use_extension("@rules_verus//verus:extensions.bzl", "verus")
verus.toolchain(version = "0.2026.02.15")
use_repo(verus, "verus_toolchains")
register_toolchains("@verus_toolchains//:all")
```

### 2. Create a Rust file to verify

```rust
// counter.rs
use vstd::prelude::*;

verus! {

pub struct Counter {
    pub value: u64,
}

impl Counter {
    pub spec fn valid(&self) -> bool {
        self.value < u64::MAX
    }

    pub fn increment(&mut self)
        requires old(self).valid(),
        ensures self.value == old(self).value + 1,
    {
        self.value = self.value + 1;
    }
}

} // verus!
```

### 3. Add BUILD.bazel

```starlark
load("@rules_verus//verus:defs.bzl", "verus_library", "verus_test")

verus_library(
    name = "counter_verified",
    srcs = ["counter.rs"],
)

verus_test(
    name = "counter_test",
    srcs = ["counter.rs"],
)
```

### 4. Build and verify

```bash
# Verify (produces stamp file on success)
bazel build //:counter_verified

# Run as test
bazel test //:counter_test
```

## Multi-File Crates

For crates with multiple source files, list all files in `srcs` and optionally specify a `crate_root`:

```starlark
verus_library(
    name = "my_proofs",
    srcs = [
        "src/lib.rs",
        "src/vec_proofs.rs",
        "src/map_proofs.rs",
    ],
    crate_root = "src/lib.rs",   # Optional: defaults to lib.rs in srcs, or srcs[0]
    crate_name = "my_proofs",    # Optional: defaults to target name
)
```

The `crate_root` file should contain `mod` declarations for the other source files:

```rust
// src/lib.rs
mod vec_proofs;
mod map_proofs;
```

## Cross-Crate Dependencies

Use `deps` to express verification dependencies between crates. Downstream targets automatically wait for upstream verification to complete.

```starlark
# Base verified library
verus_library(
    name = "foundation_proofs",
    srcs = ["foundation.rs"],
)

# Depends on foundation_proofs verification
verus_library(
    name = "runtime_proofs",
    srcs = ["runtime.rs"],
    deps = [":foundation_proofs"],
)

# Test that depends on both
verus_test(
    name = "integration_test",
    srcs = ["integration.rs"],
    deps = [
        ":foundation_proofs",
        ":runtime_proofs",
    ],
)
```

When `deps` are specified, the rule passes `--extern {crate_name}={stamp_path}` to Verus for each dependency, enabling cross-crate verification.

## API Reference

### verus_library

Verifies Rust source files with Verus. Produces a stamp file on success.

| Attribute | Type | Description |
|-----------|------|-------------|
| `srcs` | `label_list` | Rust source files to verify (`.rs`). **Required.** |
| `crate_root` | `label` | Explicit crate root file. If not set, uses `lib.rs` from srcs or `srcs[0]`. |
| `crate_name` | `string` | Crate name for `--crate-name` flag. Defaults to target name with hyphens as underscores. |
| `deps` | `label_list` | Other `verus_library` targets this depends on for `--extern` resolution. |
| `extra_flags` | `string_list` | Extra flags to pass to Verus (e.g., `["--multiple-errors", "5"]`). |

### verus_test

Test target that runs Verus verification. Passes if all proofs verify.

| Attribute | Type | Description |
|-----------|------|-------------|
| `srcs` | `label_list` | Rust source files to verify (`.rs`). **Required.** |
| `crate_root` | `label` | Explicit crate root file. If not set, uses `lib.rs` from srcs or `srcs[0]`. |
| `crate_name` | `string` | Crate name for `--crate-name` flag. Defaults to target name with hyphens as underscores. |
| `deps` | `label_list` | Other `verus_library` targets this depends on for `--extern` resolution. |
| `extra_flags` | `string_list` | Extra flags to pass to Verus. |

### `verus_strip`

Strip Verus verification annotations from Rust source files, producing plain Rust suitable for `cargo test`, `cargo kani`, `coq_of_rust`, or any standard Rust tooling.

| Attribute | Type | Required | Default | Description |
|-----------|------|----------|---------|-------------|
| `srcs` | `label_list` | Yes | — | Verus-annotated Rust source files (`.rs`) to strip |

**Output:** One stripped `.rs` file per input (same basename), with all Verus annotations removed:
- `verus! { }` macro wrapper
- `use vstd::*` imports
- `pub open spec fn` / `pub closed spec fn` / `pub proof fn` (entire items)
- `requires` / `ensures` / `invariant` / `decreases` / `recommends` clauses
- Named return type bindings: `-> (name: Type)` becomes `-> Type`
- Verus `assert(...)` proof assertions (no `!`)
- `#[verifier::*]` and `#[trigger]` attributes

### `verus_strip_test`

Test that stripping Verus annotations from source files produces output matching expected plain Rust files.

| Attribute | Type | Required | Default | Description |
|-----------|------|----------|---------|-------------|
| `verus_srcs` | `label_list` | Yes | — | Verus-annotated Rust source files |
| `plain_srcs` | `label_list` | Yes | — | Expected plain Rust files (matched by basename) |

### CLI Usage

The `verus-strip` binary is also available for direct use:

```bash
# Strip to stdout
bazel run //tools/verus-strip:verus-strip -- input.rs

# Strip to file
bazel run //tools/verus-strip:verus-strip -- input.rs -o output.rs

# Check convergence between directories
bazel run //tools/verus-strip:verus-strip -- --check src/ plain/
```

### Finding contracts that say too little

`tools/verus-gap` asks Verus, for each executable function, whether two
outcomes that both satisfy the contract for the same input must be equal. It
lists the functions where they need not be, with the open parts:

```bash
cargo run --manifest-path tools/verus-gap/Cargo.toml -- \
  --verus /path/to/verus --root src --lib lib.rs --out /tmp/gap
```

It is a report, not a gate, and an open contract is not always a mistake. For
the other functions it says "no second outcome found". That is no proof that the
contract is right: it may allow one outcome, but the wrong one, or the tool may
have missed a second one.

Verus uses the contract as it understands it. Only for functions with `&mut`
arguments the tool copies the clauses, and only if it knows every form in them.
Otherwise the function is listed as "not asked" with the reason. The same goes
for a function

- that exists only under a `cfg` the tool cannot decide, such as a target;
- with an argument of a type the tool cannot see into, also behind `&`;
- with a type parameter bounded by a trait that could let it change something
  (`Copy`, `Clone`, comparisons and the like are fine);
- where an import or a macro gives a name another meaning.

Types are looked up by name; a name that can mean two types is compared as a
whole value. The compiler confirms each name and field list the tool relies on.
Arrays, vectors and strings are compared with the `view` of vstd, not with one
the crate defines itself.

What a function changes outside its arguments is not seen, for example in a
static, or in a register whose address is a number.

A contract is judged as seen from the function's own module, where the bodies
of `closed` spec functions are visible. An implementation of a trait function is
asked with the clauses of both.

Places it does not look at are listed too: macros that may contain functions,
default bodies in traits, assumed contracts, and contracts of constants or in
attributes. Functions inside a function body, `include!` files, code switched off
by `cfg`, and trait functions without a body are left out without a line.

Before a change to the tool is merged: run the version before it and the new one
on the same set of real code, compare the verdicts (`--json`), and explain every
difference. The fixtures alone do not show a question that Verus stops
understanding.

A function that is loose on purpose gets `// verus-gap: open because <reason>`
directly above it.

## Kiln Integration Example

Verifying Kiln's safety-critical `StaticVec` bounded collection:

```starlark
verus_library(
    name = "kiln_static_vec_proofs",
    srcs = [
        "kiln-foundation/src/verus_proofs/mod.rs",
        "kiln-foundation/src/verus_proofs/static_vec_proofs.rs",
    ],
    crate_root = "kiln-foundation/src/verus_proofs/mod.rs",
    crate_name = "kiln_static_vec_proofs",
)

verus_test(
    name = "kiln_static_vec_verify",
    srcs = [
        "kiln-foundation/src/verus_proofs/mod.rs",
        "kiln-foundation/src/verus_proofs/static_vec_proofs.rs",
    ],
    crate_root = "kiln-foundation/src/verus_proofs/mod.rs",
    crate_name = "kiln_static_vec_proofs",
)
```

## Multi-Track Verification

`rules_verus` supports the multi-track verification pattern where Verus-annotated source code
is stripped to plain Rust for use with other verification and testing tools:

```
src/sem.rs (Verus-annotated)
  → verus_library (SMT/Z3 verification)
  → verus_strip → plain/src/sem.rs (plain Rust)
    → cargo test, cargo kani, cargo miri, coq_of_rust
```

```python
load("@rules_verus//verus:defs.bzl", "verus_library", "verus_strip", "verus_strip_test")

# Verify with Verus (SMT/Z3 track)
verus_library(
    name = "sem",
    srcs = ["src/sem.rs"],
)

# Strip annotations for other verification tracks
verus_strip(
    name = "sem_plain",
    srcs = ["src/sem.rs"],
)

# Ensure stripped output matches maintained plain/ directory
verus_strip_test(
    name = "sem_convergence",
    verus_srcs = ["src/sem.rs"],
    plain_srcs = ["plain/src/sem.rs"],
)
```

## Supported Platforms

| Platform | Status |
|----------|--------|
| macOS x86_64 | Supported |
| macOS aarch64 | Supported |
| Linux x86_64 | Supported |

## How It Works

1. The module extension downloads pre-built Verus binaries from GitHub releases
2. The toolchain provides the Verus binary, Z3 SMT solver, and vstd standard library
3. `verus_library` runs Verus verification and produces a stamp file on success
4. `verus_test` wraps verification as a Bazel test target for CI integration
5. Cross-crate `deps` ensure verification ordering via stamp file dependencies
6. `verus_strip` removes Verus annotations to produce plain Rust for other tools

### Hermetic Rust Toolchain

The Verus toolchain extension automatically downloads and bundles the matching Rust nightly
sysroot (`librustc_driver`, `libstd`, etc.) alongside the Verus binaries. This means:

- **No host `rustup` required** — the sysroot is hermetically provisioned
- **No `rules_rust` toolchain registration needed** — consumers don't need to know which nightly
  Verus was built against
- **Full sandbox support** — all files are available as Bazel inputs
- **`rules_rust` is only needed for `verus_strip`** (building from source via `crate_universe`),
  and uses a low minimum version (`>= 0.58.0`) to avoid conflicts.
  The 0.58.0 floor is required because earlier releases used the Bazel
  built-in `CcInfo` symbol that current Bazel has removed.

## License

Apache-2.0

---

<div align="center">

<sub>Part of <a href="https://github.com/pulseengine">PulseEngine</a> &mdash; a WebAssembly Component Model engine for safety-critical systems, with machine-checked proofs for parts of it</sub>

</div>
