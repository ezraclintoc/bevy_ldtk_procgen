//! **Tiny Delve**: a small roguelite built on `bevy_ldtk_procgen`.
//!
//! Each floor is a dungeon the library generates from the rooms authored in
//! the bundled LDtk project. Somewhere on it is a rune; find it, then take the
//! ladder down to a bigger, meaner floor. How deep can you go?
//!
//! Run: `cargo run --release --example game`
//!
//! Controls: **WASD** move · **Arrows** swing your sword that way (hold to
//! keep swinging) · **Space** swing where you face · **Shift** dash (you
//! can't be hurt mid-dash) · **Enter** start.
//!
//! # What it shows about the library
//!
//! - **Bounded floors at runtime.** [`MaxRooms`] grows with depth and
//!   [`GenerationStart`] picks a spawn room per floor; a [`Regenerate`]
//!   with the floor's own seed swaps the dungeon. [`GenerationSettled`] says
//!   the floor is done.
//! - **The Layout is truth.** Walls, the minimap and room roles all come
//!   from `Layout` + `Catalog`, never from spawned entities. Rooms far from
//!   the player are culled; what happened in them (dead monsters, opened
//!   chests) is keyed by placement, so it survives.
//! - **Gameplay attached on `RoomSpawned`.** Monsters and chests are put
//!   into a room when it spawns, and leave when it's culled.
//! - **No engine meaning for rooms.** Which room is a vault, an arena or a
//!   hall is this game's decision (`level::Role`), made from the room's size
//!   and doors.

// Bevy systems take `Res`/`Query` by value, and game maths moves between
// tile integers and pixel floats on purpose; neither is a bug here.
#![allow(
    clippy::needless_pass_by_value,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_lossless
)]

use bevy::prelude::*;
use bevy_ecs_ldtk::prelude::*;
use bevy_ldtk_procgen::prelude::*;

mod actors;
mod devtools;
mod floor;
mod hud;
mod level;
mod sheet;

const MAP: &str = "tiny-dungeon/ezraclintoc_kenney-tiny-dungeon_16px_fixeddoors.ldtk";

/// Rooms within this many px of the player have entities; a floor is small
/// enough to be placed in full at once (the generation ring covers it).
const VIEW_RADIUS: f32 = 360.0;
const WHOLE_FLOOR: f32 = 100_000.0;
/// World px per screen px: the 16 px art at 3×.
const ZOOM: f32 = 1.0 / 3.0;

#[derive(States, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum Screen {
    #[default]
    Title,
    Playing,
    GameOver,
}

fn main() {
    App::new()
        .add_plugins(
            DefaultPlugins
                .set(ImagePlugin::default_nearest())
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Tiny Delve".into(),
                        ..default()
                    }),
                    ..default()
                }),
        )
        .add_plugins(LdtkPlugin)
        .add_plugins(
            GeneratorPlugin::new(MAP, VIEW_RADIUS)
                .with_generation_radius(WHOLE_FLOOR)
                // Every floor starts at the origin, wherever the player
                // stood on the last one, and a seed always gives the same
                // floor.
                .with_order(GenerationOrder::FromOrigin)
                .with_max_rooms(14, CountBy::All),
        )
        .insert_resource(ClearColor(Color::srgb(0.06, 0.05, 0.08)))
        .init_state::<Screen>()
        .add_plugins((
            sheet::plugin,
            level::plugin,
            floor::plugin,
            actors::plugin,
            hud::plugin,
            devtools::plugin,
        ))
        .add_systems(Startup, spawn_camera)
        .add_systems(Update, report_failure)
        .run();
}

fn spawn_camera(mut commands: Commands) {
    commands.spawn((
        Camera2d,
        Projection::Orthographic(OrthographicProjection {
            scale: ZOOM,
            ..OrthographicProjection::default_2d()
        }),
    ));
}

fn report_failure(mut failed: MessageReader<GenerationFailed>) {
    for GenerationFailed(errors) in failed.read() {
        for error in errors.iter() {
            error!("the dungeon can't be built: {error:?}");
        }
    }
}
