# `tools/count_functions.py`

A standalone Python 3 tool that counts Rust **function definitions** in one or
more crate directories. Standard library only: no third-party dependencies, no
cargo/rustc invocation, no knowledge of this workspace's crate list baked in -
you point it at paths (or `name=path` pairs) at run time.

Python is the implementation language on purpose: the counter is a lexical pass
over source text, `python3` is already present on every CI runner and developer
machine this repo targets, and a Rust binary would need a build step before the
number could be printed. A Rust implementation would be justified only if the
counter grew into something that must run inside the workspace's own tooling
crates; that is not the case here.

## Run it

```bash
# one crate directory (walked recursively for *.rs)
tools/count_functions.py crates/codemason-config

# several directories, or a single file
tools/count_functions.py crates/codemason-config/src crates/codemason-types/src
tools/count_functions.py crates/codemason-types/src/id.rs

# explicit crate name + path, in either spelling
tools/count_functions.py my-crate=crates/codemason-config/src
tools/count_functions.py --crate my-crate crates/codemason-config/src

# production code only, and no build/vendor/generated trees
tools/count_functions.py . --exclude-tests --exclude-generated

# machine-readable
tools/count_functions.py crates/codemason-gui/src --json

# verify the counting rules
tools/count_functions.py --self-test
```

Exit status is `0` on success, `1` when `--self-test` finds a wrong count, and
`2` on a usage error or a missing path.

### Default output

A table per crate - per-file counts, a per-crate `total`, and a `grand_total`:

```
codemason-config  (crates/codemason-config)
  config.rs                151
  dir_lists.rs              24
  i18n.rs                   22
  runtime_flag.rs           13
  total                    425

grand total: 425 function definition(s) in 83 file(s) (tests excluded)
```

File rows are sorted by count (descending) then name, so the largest files come
first.

### `--json`

```json
{
  "crates": [
    {
      "name": "my-crate",
      "path": "crates/codemason-config/src",
      "files": [{ "file": "config.rs", "count": 151 }],
      "total": 371
    }
  ],
  "grand_total": 371
}
```

`files[].file` is relative to the crate path (a bare file name when the target
itself is a file). `grand_total` is the sum of every crate `total`.

## What is counted

* **Free functions** - `fn foo() {}`, and every modifier form: `pub`,
  `pub(crate)`, `async`, `const`, `unsafe`, `extern "C" fn`, `default`.
* **Inherent-impl and trait-impl methods** - `impl Type { fn m(&self) {} }`,
  `impl Trait for Type { fn m(&self) {} }`.
* **Trait method declarations and provided methods** - both
  `fn sig(&self) -> bool;` (no body) and `fn provided(&self) {}`.
* **Extern-block declarations** - `extern "C" { fn c_binding(x: i32); }`.
* **Nested functions** - `fn outer() { fn inner() {} }` counts as two.
* **Functions inside a macro *invocation*** - syntactically visible items such
  as `wrap! { fn visible() {} }` are counted, because the `fn` item is written
  out in the source.

## What is not counted

* **`fn` inside comments or doc comments** - `//`, `///`, `//!`, `/* */` and
  nested block comments are blanked before counting.
* **`fn` inside string, byte-string or raw-string literals** - `"fn x() {}"`,
  `b"..."`, `r#"..."#`, `r##"..."##`.
* **Closures** - `|x| x + 1`, `move || ...`, and `static P: fn(i32) -> i32 = |x| x;`
  are not `fn` items.
* **`fn` in a type position** - `fn(i32) -> i32` as a parameter, return type or
  field type has no identifier after the keyword and is skipped.
* **`macro_rules!` bodies** - `macro_rules! m { () => { fn gen() {} } }` defines
  no function until the macro is expanded somewhere, and the body is a token
  tree; it is excluded (and reported by nothing) rather than counted.
* **Character literals and lifetimes** - `'\''`, `'"'`, `'\u{1F600}'` are
  blanked; `'a`, `'static` are recognised as lifetimes and left alone.

## Flags

| Flag | Effect |
| --- | --- |
| `--exclude-tests` | Drop functions inside a `#[cfg(test)]` / `#[cfg(all(test, ...))]` module, functions carrying a test attribute (`#[test]`, `#[tokio::test]`, `#[rstest]`, `#[test_case]`, `#[quickcheck]`, `#[proptest]`), and every function in a file gated by `#![cfg(test)]`. `cfg(not(test))` is not a test gate and is still counted. |
| `--exclude-generated` | Skip files whose first five lines contain a `@generated` marker, and skip directories named `target/`, `vendor/` or `build/`. |
| `--crate NAME PATH` | Name one crate explicitly (repeatable), for a path whose last component is not a useful crate name. The positionals also accept `name=path` / `name:path`. |
| `--json` | Emit the JSON document above instead of the table. |
| `--self-test` | Run the counter against a built-in fixture that mixes free functions, generics, impl methods, trait signatures, an extern block, nested functions, closures, `macro_rules!` bodies, comments, strings and raw strings; assert the expected production / test / total counts and assert that no forbidden name leaked in. Exit non-zero on any mismatch. |

Dot-directories (`.git`, `.claude/worktrees`, ...) are always skipped, so a scan
started at the repository root does not count the same sources twice through a
second checkout.

## How it works

1. **Mask.** One pass over the file blanks comments, doc comments, string
   literals, raw strings and char literals, preserving byte offsets and
   newlines. Everything downstream reads the masked text, so a `fn` in prose or
   in a string cannot be seen.
2. **Find `fn`.** Every standalone `fn` token must be followed by an identifier
   to be a declaration; anything else (`fn(`, `fn ()`) is a type.
3. **Classify.** Walk backwards over `#[...]` attributes and item modifiers to
   decide whether the item is a test, and forward past generics/parameters/return
   type to decide whether it has a body (`{}`, a declaration) or not (`;`).
4. **Attribute scopes.** `#[cfg(test)]` / test attributes are also applied at
   `mod` and file (`#![cfg(test)]`) level, so whole test modules are excluded by
   range rather than one function at a time.

## Known limitations of the heuristic

* **No macro expansion.** A function generated by a `macro_rules!` invocation
  (`impl_foo!(T);`) does not appear in the source and is not counted; a `fn`
  written inside a `macro_rules!` *definition* is counted only if it is outside
  the macro body (inside the body it is skipped). Derive-generated impls and
  `#[proc_macro]` output are invisible for the same reason.
* **Item modifiers are a fixed list.** A modifier not in `pub`, `pub(..)`,
  `async`, `const`, `unsafe`, `extern`, `default`, `crate`, `super`, `self`,
  `impl` breaks the backward attribute scan, so an unusual attribute layout can
  make a function look untagged. This only affects *classification* (test vs
  production), never the total.
* **Test detection is name/attribute based.** A helper written inside a
  non-`cfg(test)` module but only used by tests is counted as production, and a
  test in a `tests/` integration directory is production unless the file is
  `#![cfg(test)]`-gated or the function carries a test attribute. Use
  `--exclude-tests` for the number you want, and read the flag's definition
  above rather than assuming it matches "code compiled only for tests".
* **`if`/`match`-guarded cfg.** `#[cfg(feature = "x")]` is not `cfg(test)`, so
  feature-gated functions count as production.
* **Unterminated literals.** An unterminated string or raw string is left
  unmasked rather than guessed at; the rest of the file is still counted, and a
  `fn` inside the unterminated text can therefore be counted.
* **Non-UTF-8 files** are read with `errors="replace"` and still counted, so a
  byte that is not valid UTF-8 in an identifier can shift a name.
* **Rust files only.** `.rs` is the only extension walked. A `build.rs` and a
  `tests/*.rs` file count the same way as library source; scope the path (e.g.
  `crate/src`) if you want library-only numbers.
* **Counts, not lines.** This tool says how many functions a crate defines, not
  how long they are - use `tools/func_length.py` or
  `tools/analyze_function_lengths.py` for length.

## Cross-check

`scripts/count_definitions.py` is the older, multi-language counter and agrees on
production totals: on `crates/codemason-config/src` both report 371, and on
`crates/codemason-gui/src` both report 763. This tool differs deliberately in two
places: it always includes body-less trait/impl declarations (the script gates
them behind `--include-declarations`), and it never counts `macro_rules!` bodies
(the script reports them separately). That is why `crates/codemason-agent/src`
reads 2386 here against 2356 there - the 30 difference is exactly the
declarations the script lists as excluded.
