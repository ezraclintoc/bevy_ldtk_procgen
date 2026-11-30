# AGENTS.md

Guidance for AI coding agents working in this repository.

## Design documents

In every clone: the crate docs in `src/lib.rs` (the consumer contract, mostly doctests)
and `spec.md` (the placement algorithm, plus a performance log). Read them first.

The maintainer also keeps `DESIGN.md` (the contract in full) and `ARCHITECTURE.md` (the
implementation map) **locally**; they are gitignored. If you have them, they win where
this file disagrees about intended behaviour, and this file is the thing to fix. The
`§` references below point into `DESIGN.md`; without it, flag any disagreement between
this file, `src/lib.rs` and `spec.md` instead of resolving it yourself.

## What this is

`bevy_ldtk_procgen` is a **library crate** (Bevy 0.20 / `bevy_ecs_ldtk` 0.16) that
procedurally connects LDtk levels into a dungeon at runtime. There are no `[[bin]]`
targets.

**Status:** 0.1.0 is published on crates.io. The rewrite is implemented; work now is fixes and the 0.2 API.

## Layout of the tree

| Path | What |
|---|---|
| `src/generator/` | No Bevy ECS (it reads `bevy_ecs_ldtk`'s `LdtkJson` types, nothing else): `Catalog`, `Layout`, placement, weights, spatial hash. Unit-tested against the bundled LDtk projects. |
| `src/plugin/` | The Bevy layer: `GeneratorPlugin`, resources, messages, the per-frame systems. |
| `src/lib.rs` | Crate docs (the consumer guide) and the prelude. |
| `tests/end_to_end.rs` | Headless app tests (`MinimalPlugins`, no GPU). No `TransformPlugin`: write `GlobalTransform` directly when a test moves an anchor. |
| `examples/` | `minimal`, `halls`, `meta`, `testing`, sharing `examples/common/`. `nix build` packages `minimal`. |

Loading the LDtk project takes wall-clock time on the asset task pool, so an
end-to-end test must wait for the first placement (or for `GenerationState::Ready`),
never a fixed frame count; a fixed count passes on an idle machine and flakes on a busy
one.

Names from the deleted first implementation that no longer mean anything:
`WorldState`, `RoomType`, `WorldPlugin::debug`, `find_bridging_room`, `poll_task`,
`regenerate_on_key`, `src/world/`. Do not recreate them.

## Vocabulary

From `DESIGN.md` §1. These five terms are load-bearing; do not invent synonyms.

| Term | Meaning |
|---|---|
| **Catalog** | Every room definition parsed from the `.ldtk`, plus derived indices. Immutable after load. |
| **RoomDef** | One authored room: size, doors, tags, weight. Lives in the Catalog. |
| **Layout** | The record of which rooms were placed where. Append-only. The generator's output. |
| **Placement** | One entry in the Layout: a `RoomId` plus an origin. `Copy`. |
| **Anchor** | Entities carrying `GenerationAnchor`. Generation follows them. |

## Invariants

These are the mistakes that are expensive to discover late. Each one is specified in
`DESIGN.md`; they are restated here because they are easy to violate while writing
otherwise-reasonable code.

- **The Layout is truth; spawned entities are a cache over it.** Culling despawns
  entities and must never mutate the Layout. If it does, doors reopen, revisited areas
  regenerate differently, and the seed stops reproducing.
- **Never iterate a `HashMap` during placement.** Iteration order varies run to run and
  silently destroys determinism *even with a fixed seed*. Direction-keyed indices are a
  4-element array indexed by discriminant.
- **Never hardcode a tile size.** Read `gridSize` from the LDtk project. The old
  implementation inferred door direction with `if entity.width != 16`, which is the
  direct reason a 512px-grid project could not load. The repo now ships an 18px tileset
  specifically so that assumption cannot hide.
- **`RoomId` is a newtype over `u32`, constructible only by the Catalog.** Not a bare
  `usize` — it must not be confusable with a door index or a placement index. Because
  IDs cannot be forged, catalog lookup is provably in-bounds, which is what removes the
  indexing panic *by construction* rather than by scattering `.get()` calls.
- **Placements hold a `RoomId`, never a cloned `RoomDef`.** The definition lives exactly
  once, in the Catalog.
- **There are no reserved tags, of either kind.** Bool tags come from one project-wide
  `LocalEnum.RoomTags` (checkboxes, absent = `false`); float tags are named `Float`
  fields (`danger`, `loot`, ...; absent = `0.0`). Both are interned to a small integer
  (`TagId` / `FloatTagId`) at catalog build — never `String`-keyed at runtime, and never
  looked up by name inside the placement loop. Do not add engine meaning to any tag
  name, including `boss`, `shop`, `corridor` — see `DESIGN.md` §2.
- **There is no separate `weight` field.** A room's base selection weight is its
  `weight` float tag (absent → `1.0`, the one deliberate exception to float tags'
  usual `0.0` default).
- **`PlacementCounters::tag_counts` is a `Vec`, not a `HashMap`.** This is the entire
  reason tags are interned (previous two bullets) — a `TagId` is an array index.
- **Every error variant names the offending level**, and `CatalogError` is
  `#[non_exhaustive]`. "Invalid room" without a name is not actionable.
- **No implicit camera fallback for the anchor**, and **no runtime keybindings** in the
  library. The old code registered an unconditional `R`-to-regenerate handler, stealing
  that key from every consumer.

### Generation is synchronous

**This reverses the previous architecture.** Placement runs on the main thread inside a
per-frame `PlacementBudget` (`DESIGN.md` §5): a room count under the default
`GenerationOrder::NearestAnchor`, so a seed doesn't depend on machine speed, and a time
cap under `FromOrigin`. It is *not* on `AsyncComputeTaskPool`.

If you find guidance anywhere — an old commit message, a stale comment, an earlier
version of this file — saying generation must stay off the main thread, that guidance is
obsolete. Placement costs microseconds per room (current numbers are in `spec.md`'s
benchmark log); the frame-time problem was `bevy_ecs_ldtk` spawning tilemap entities, which is throttled separately.

Going synchronous is what lets meta-generation read live world state with no snapshotting
and no `Send + Sync` bounds, and makes determinism trivial instead of something to defend.

## Environment

The flake's devShell is the supported environment (NixOS, or any host with Nix); it
provides everything, so do not expect system-wide Rust to match. Without Nix you need
the system libraries below findable by `pkg-config` and, to run a window,
`LD_LIBRARY_PATH`.

```bash
nix develop          # cargo, rustc, rust-analyzer, clippy, rustfmt, prek, typos
```

Bevy `dlopen`s its graphics, input, and audio backends, so the devShell exports
`LD_LIBRARY_PATH` covering `vulkan-loader`, `libGL`, `wayland`, `libxkbcommon`, X11, and
`alsa-lib`. **Running a windowed example outside `nix develop` fails at window creation,
not at compile time.** If a graphics or audio backend fails to load, check that you are
in the devShell before touching any code.

`src` in the flake filters out `target`, `result`, and `.direnv` so the build does not
copy a multi-gigabyte target directory into the Nix store.

## Commands

```bash
cargo test                                    # headless, no GPU needed
cargo clippy --all-targets --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps   # what nightly CI runs; catches broken doc links
cargo fmt --all
prek run --all-files                          # typos + fmt + clippy
prek install                                  # one-time git hook install
```

## Lint policy

This is the part most likely to surprise you.

Lint levels live in `Cargo.toml` under `[lints.rust]` / `[lints.clippy]`, and apply to
every target in the package — lib, examples, and tests alike. The clippy pre-commit hook
deliberately does **not** pass `-D warnings`; the deny/warn split in `Cargo.toml` is the
policy, so `deny` blocks a commit and `warn` does not.

**`deny` means: this crate must not panic.** A library has no business aborting its
host's process. Denied: `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`,
`unreachable`, `exit`, `indexing_slicing`, `panic_in_result_fn`, `unwrap_in_result`.

Rules for agents:

- **Never add an `.unwrap()`, `.expect()`, `panic!`, or bare `a[i]` index to non-test
  code.** Use `let ... else`, `?`, `.get()`, `.first()`, or return an `Option`/`Result`.
- **Never silence a deny lint with `#[allow]` to make a build pass.** If a panic is
  genuinely unavoidable, say so and ask; do not decide unilaterally.
- `clippy.toml` already relaxes the panic lints inside `#[cfg(test)]` and `#[test]`.
  Tests may unwrap freely — do not add `#[allow]` attributes there.

`warn`-level lints cover cast lossiness (`cast_possible_truncation`,
`cast_precision_loss`, `cast_sign_loss`, `cast_lossless`), `float_cmp`, and public-API
docs (`missing_docs`, `missing_panics_doc`, `missing_errors_doc`, `doc_markdown`,
`unreachable_pub`), and `needless_pass_by_value`, among others; `Cargo.toml` is the full
list.

The lint config is a design constraint, not decoration: the error taxonomy in
`DESIGN.md` §6 exists because every panic the old implementation had was a missing error
variant. `.expect("No spawn room found.")` became `NoStartRoomMatched`.

Clippy has no deny-level hits; a red run means you broke it. There is a backlog of
warn-level ones, the largest share `needless_pass_by_value` on Bevy systems (which take
`Res`/`Query` by value by design). Don't add to it: compare
`cargo clippy --all-targets 2>&1 | grep -c '^warning'` before and after your change.

## Assets

| File | Grid | Committed? |
|---|---|---|
| `assets/kenney_tiny-dungeon_16px.png` | 16px | Yes — CC0 |
| `assets/kenney_pixel-platformer_18px.png` | 18px | Yes — CC0 |
| `assets/maaot_mossy-cavern_512px.png` | 512px | **No** — license forbids redistribution |
| `assets/ezraclintoc_kenney-tiny-dungeon_16px_fixeddoors.ldtk` | 16px | Yes |
| `assets/ezraclintoc_maaot-mossy-cavern_512px_variabledoors.ldtk` | 512px | **No** — references the ungitted PNG above; kept as a local fixture only |

Rules:

- **Check the licence before committing any art.** CC0 only. Several popular itch.io
  packs (Maaot, Elthen) permit commercial use but forbid redistribution, which a public
  git repo does by definition. If an asset is not CC0, add it to `.gitignore` and
  document a download step in the README instead.
- The three grid sizes are deliberate test coverage. 16 and 18 are both committed
  because 18 is not a power of two and shares no factor structure with 16, so it flushes
  out hardcoded `16`s and `>> 4`s that an 8px or 32px tileset would pass straight
  through. 512px is the extreme case, available locally only.
- Naming convention: `<author>_<pack>_<gridsize>px.png` for tilesets,
  `<author>_<pack>_<gridsize>px_<variant>.ldtk` for projects.

## Conventions

- Commit messages: Conventional Commits, `type(scope): Description`. Types in use:
  `feat`, `fix`, `docs`, `test`, `chore`. (Older commits are inconsistent about the colon; new ones
  should include it.)
- `typos` runs over all text files and the repo is currently clean; keep it that way.
- **Adding a room is an LDtk-editor task, not a code task.** Never add hardcoded room
  definitions to Rust. This is the project's central promise — see `DESIGN.md` §10,
  "Not a level editor."
- **Undecided, on purpose:** bounded mode, global invariants, door order, spatial
  bounds, hot-reload. If your work depends on one of them, raise it first; it is
  deferred, not decided. (`DESIGN.md` has the reasoning, under **Deferred**, and the
  reasoning behind decisions already made, under **Resolved during design**.)
