//! The bundled LDtk projects, for tests. One place for their paths, so a move
//! under `assets/` is a one-line change.

use bevy_ecs_ldtk::ldtk::LdtkJson;

use crate::generator::catalog::{Catalog, build_catalog};

/// 16px Kenney Tiny Dungeon catalog: 44 rooms, fixed-width doors.
pub(crate) const TINY_DUNGEON_16PX: &str =
    "tiny-dungeon/ezraclintoc_kenney-tiny-dungeon_16px_fixeddoors.ldtk";

/// 18px Kenney Pixel Platformer Blocks catalog: 23 rooms. 18 is not a power
/// of two, so a hardcoded 16 or `>> 4` anywhere fails against it.
pub(crate) const PLATFORMER_BLOCKS_18PX: &str =
    "pixel-platformer-blocks/ezraclintoc_kenney-pixel-platformer-blocks_18px_fixeddoors.ldtk";

/// A bundled project's raw JSON, by path under `assets/`.
pub(crate) fn project(path: &str) -> LdtkJson {
    let path = format!("{}/assets/{path}", env!("CARGO_MANIFEST_DIR"));
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{path} is not valid LDtk JSON: {e}"))
}

/// A bundled project's catalog, which must validate.
pub(crate) fn catalog(path: &str) -> Catalog {
    build_catalog(&project(path)).unwrap_or_else(|e| panic!("{path} should validate: {e:?}"))
}
