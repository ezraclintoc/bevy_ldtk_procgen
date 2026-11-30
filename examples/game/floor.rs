//! A run, and the floors it descends through.
//!
//! Each floor is one bounded dungeon: [`MaxRooms`] grows with depth and a
//! [`Regenerate`] with the floor's own seed throws the last one away. When
//! the generator reports [`GenerationSettled`] the floor is complete, and the
//! game finishes it: doors left open at the ceiling are bricked up, the
//! walkable map is built, the rune goes at the far end by walking distance
//! and the ladder far from both it and the start. A floor that closed up
//! much smaller than asked for is rerolled with the next seed.
//!
//! What happens in a room (enemies killed, chest opened) is stored by the
//! room's placement origin, never on its entities: rooms far from the player
//! are despawned and respawned from the Layout, and the game state follows
//! the same rule as the library, so a room you cleared stays cleared.

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;
use bevy_ldtk_procgen::prelude::*;
use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};

use crate::Screen;
use crate::actors::{Kind, Player};
use crate::hud::Toast;
use crate::level::{Role, Rooms, Walkable};
use crate::sheet::{Sheet, cell};

/// Rooms on the first floor; each floor down adds [`ROOMS_PER_DEPTH`].
const FIRST_FLOOR_ROOMS: usize = 14;
const ROOMS_PER_DEPTH: usize = 5;
const MAX_FLOOR_ROOMS: usize = 70;

/// Everything about the current run that survives from floor to floor.
#[derive(Resource, Debug, Clone)]
pub(crate) struct Run {
    pub depth: u32,
    pub gold: u32,
    /// All gold ever picked up; spending doesn't lower the score.
    pub looted: u32,
    pub hp: i32,
    pub max_hp: i32,
    pub sword: i32,
    pub kills: u32,
    pub seed: u64,
}

impl Run {
    pub(crate) fn new(seed: u64) -> Self {
        Self {
            depth: 1,
            gold: 0,
            looted: 0,
            hp: 5,
            max_hp: 5,
            sword: 1,
            kills: 0,
            seed,
        }
    }

    pub(crate) fn score(&self) -> u32 {
        self.looted + (self.depth - 1) * 100 + self.kills * 5
    }

    fn floor_seed(&self) -> u64 {
        // SplitMix64 of (run seed, depth): neighbouring depths get unrelated
        // dungeons.
        let mut z = self
            .seed
            .wrapping_add(u64::from(self.depth).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// The best score this session.
#[derive(Resource, Default)]
pub(crate) struct Best(pub u32);

/// What was in a room, and what's left of it.
#[derive(Debug, Clone, Default)]
pub(crate) struct RoomState {
    pub enemies: Vec<(Kind, Vec2, bool)>,
    pub chest: Option<(Vec2, bool)>,
}

/// The floor being played.
#[derive(Resource, Default)]
pub(crate) struct Floor {
    /// The seed this floor was generated from.
    pub seed: u64,
    /// Waiting for the generator to finish this floor.
    pub awaiting: bool,
    /// Generated and finished: actors may move.
    pub ready: bool,
    /// Per-room state, by placement origin.
    pub rooms: HashMap<TilePos, RoomState>,
    /// Placements the player has stood in, for the map.
    pub visited: HashSet<PlacementId>,
    pub rune_room: Option<PlacementId>,
    /// The rune room's origin, so its guards can be spawned with it.
    pub rune_at: Option<TilePos>,
    pub exit_room: Option<PlacementId>,
    pub has_rune: bool,
    /// Door tiles that led nowhere and were bricked up.
    pub sealed: HashSet<IVec2>,
    /// Rooms this floor asked the generator for.
    pub target_rooms: usize,
    /// How many times this floor came out too small and was rerolled.
    pub rerolls: u32,
    /// The generator reported this seed's floor settled. A flag, not the
    /// message: messages expire after two frames, room grids may not have.
    pub settled: bool,
}

/// Ask for a new floor at `Run::depth`.
#[derive(Message, Debug, Clone, Copy)]
pub(crate) struct NewFloor;

/// Despawned when the floor changes.
#[derive(Component)]
pub(crate) struct FloorScoped;

#[derive(Component)]
pub(crate) struct Rune;

#[derive(Component)]
pub(crate) struct Ladder;

pub(crate) fn plugin(app: &mut App) {
    app.init_resource::<Floor>()
        .init_resource::<Best>()
        .insert_resource(Run::new(0))
        .add_message::<NewFloor>()
        .add_systems(OnEnter(Screen::Playing), begin_run)
        // Before the generator's systems, so the new MaxRooms, start room
        // and Regenerate all land together in the same frame.
        .add_systems(
            Update,
            start_floor
                .before(GenerationSet::Weights)
                .run_if(in_state(GenerationState::Ready)),
        )
        // After them (PostUpdate), so every DoorAbandoned and the settle of
        // the frame are seen together.
        .add_systems(
            PostUpdate,
            (collect_abandoned, finish_floor)
                .chain()
                .run_if(in_state(GenerationState::Ready)),
        )
        .add_systems(
            Update,
            (track_visits, take_rune, use_ladder, pulse_ladder).run_if(in_state(Screen::Playing)),
        );
}

fn begin_run(
    mut run: ResMut<Run>,
    mut floor: ResMut<Floor>,
    mut new_floor: MessageWriter<NewFloor>,
) {
    *run = Run::new(rand::random());
    floor.ready = false;
    new_floor.write(NewFloor);
}

/// Resets the floor, sizes and seeds the next dungeon, and moves the player
/// to the origin, where the start room will be centred.
#[allow(clippy::too_many_arguments)]
fn start_floor(
    mut requests: MessageReader<NewFloor>,
    run: Res<Run>,
    catalog: Res<CatalogRes>,
    mut floor: ResMut<Floor>,
    mut walkable: ResMut<Walkable>,
    mut ceiling: ResMut<MaxRooms>,
    mut start: ResMut<GenerationStart>,
    mut regenerate: MessageWriter<Regenerate>,
    mut player: Query<&mut Transform, With<Player>>,
    scoped: Query<Entity, With<FloorScoped>>,
    mut toast: ResMut<Toast>,
    mut commands: Commands,
) {
    if requests.read().count() == 0 {
        return;
    }
    for entity in &scoped {
        commands.entity(entity).try_despawn();
    }
    let seed = run.floor_seed();
    let rooms =
        (FIRST_FLOOR_ROOMS + ROOMS_PER_DEPTH * (run.depth as usize - 1)).min(MAX_FLOOR_ROOMS);
    *floor = Floor {
        seed,
        awaiting: true,
        target_rooms: rooms,
        ..default()
    };
    *walkable = Walkable::default();
    ceiling.0 = Some((rooms, CountBy::All));

    // Begin in one of the authored spawn rooms, a different one per floor.
    let spawns: Vec<&str> = catalog
        .iter()
        .filter(|def| def.identifier.starts_with("Room_Spawn"))
        .map(|def| def.identifier.as_str())
        .collect();
    let mut rng = SmallRng::seed_from_u64(seed);
    start.0 = if spawns.is_empty() {
        StartRoom::Any
    } else {
        spawns
            .get(rng.random_range(0..spawns.len()))
            .map_or(StartRoom::Any, |name| StartRoom::Named((*name).to_string()))
    };

    for mut transform in &mut player {
        transform.translation.x = 0.0;
        transform.translation.y = 0.0;
    }
    regenerate.write(Regenerate { seed: Some(seed) });
    toast.show(format!("Depth {}", run.depth));
}

/// A door the generator gave up on (its weights excluded everything that
/// fit) is a gap into nothing; brick it up like the ceiling's leftovers.
fn collect_abandoned(
    mut abandoned: MessageReader<DoorAbandoned>,
    generated: Res<GenerationSeed>,
    layout: Res<LayoutRes>,
    catalog: Res<CatalogRes>,
    mut floor: ResMut<Floor>,
) {
    // Doors of the previous floor's dungeon are none of this floor's business.
    if generated.0 != floor.seed || !floor.awaiting {
        abandoned.clear();
        return;
    }
    for event in abandoned.read() {
        let Some((_, placement)) = layout.placement_at(&catalog, event.at) else {
            continue;
        };
        let Some(def) = catalog.get(placement.room) else {
            continue;
        };
        let width = def
            .doors
            .iter()
            .find(|door| door.dir == event.dir && placement.origin + door.local_pos == event.at)
            .map_or(1, |door| door.width);
        floor.sealed.extend(door_tiles(event.at, event.dir, width));
    }
}

fn door_tiles(at: TilePos, dir: Dir, width: u8) -> impl Iterator<Item = IVec2> {
    (0..i32::from(width)).map(move |i| match dir {
        Dir::N | Dir::S => IVec2::new(at.x + i, at.y),
        Dir::E | Dir::W => IVec2::new(at.x, at.y + i),
    })
}

fn room_center(layout: &Layout, catalog: &Catalog, id: PlacementId, grid: f32) -> Option<Vec2> {
    let placement = layout.get(id)?;
    let def = catalog.get(placement.room)?;
    let min = Vec2::new(placement.origin.x as f32, placement.origin.y as f32);
    let size = Vec2::new(def.size.width as f32, def.size.height as f32);
    Some((min + size / 2.0) * grid)
}

/// The generator has finished the floor: brick up dead doors, build the
/// walkable map, place the rune and the ladder.
#[allow(clippy::too_many_arguments)]
fn finish_floor(
    mut settled: MessageReader<GenerationSettled>,
    seed: Res<GenerationSeed>,
    layout: Res<LayoutRes>,
    catalog: Res<CatalogRes>,
    rooms: Res<Rooms>,
    sheet: Res<Sheet>,
    mut floor: ResMut<Floor>,
    mut walkable: ResMut<Walkable>,
    mut player: Query<&mut Transform, With<Player>>,
    mut regenerate: MessageWriter<Regenerate>,
    mut commands: Commands,
) {
    if settled.read().count() > 0 && seed.0 == floor.seed {
        floor.settled = true;
    }
    // Room grids load a frame or two after the catalog.
    if !floor.settled || !floor.awaiting || !rooms.is_loaded() {
        return;
    }
    if seed.0 != floor.seed || layout.placed_count() == 0 {
        return;
    }
    let grid = catalog.grid_size() as f32;

    // Closure bias can seal a dungeon well short of its ceiling. A tiny
    // floor is over in seconds, so reroll it (a few times at most).
    let mut reroll = |floor: &mut Floor| {
        floor.rerolls += 1;
        floor.seed = floor.seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        floor.sealed.clear();
        floor.settled = false;
        regenerate.write(Regenerate {
            seed: Some(floor.seed),
        });
    };
    if layout.placed_count() * 10 < floor.target_rooms * 7 && floor.rerolls < 4 {
        reroll(&mut floor);
        return;
    }

    // Doors still open at the ceiling lead nowhere.
    for (_, open) in layout.open_doors() {
        let Some(at) = open_door_pos(&layout, &catalog, *open) else {
            continue;
        };
        let door = layout
            .get(open.placement)
            .and_then(|p| catalog.get(p.room))
            .and_then(|def| def.doors.get(open.door as usize));
        if let Some(door) = door {
            floor.sealed.extend(door_tiles(at, door.dir, door.width));
        }
    }
    for &tile in &floor.sealed {
        commands.spawn((
            sheet.sprite(cell::BRICKS, grid),
            Transform::from_translation(((tile.as_vec2() + 0.5) * grid).extend(2.0)),
            FloorScoped,
        ));
    }
    *walkable = Walkable::build(&layout, &catalog, &rooms, &floor.sealed);

    // The rune goes at the far end of the floor, by walking distance, and
    // the ladder somewhere far from both the start and the rune: the floor
    // is crossed, then crossed back a different way. Vaults never hold
    // either, so their chests stay optional detours; an arena is preferred
    // for the rune and a hall for the ladder.
    let centers: Vec<(PlacementId, Vec2, Role)> = layout
        .iter()
        .filter_map(|(id, p)| {
            Some((
                id,
                room_center(&layout, &catalog, id, grid)?,
                rooms.role(p.room),
            ))
        })
        .collect();
    let Some(&(start_id, start_centre, _)) = centers.first() else {
        return;
    };
    // A room's centre can be a pillar; walk from real floor.
    let start = walkable.nearest_floor(start_centre).unwrap_or(start_centre);
    let from_start = walkable.walk_distances(start);
    // Vaults are never on the route: their chests stay optional detours.
    let farthest = |dist: &dyn Fn(PlacementId) -> u32, prefer: Role, skip: &[PlacementId]| {
        centers
            .iter()
            .filter(|(id, _, role)| *id != start_id && *role != Role::Vault && !skip.contains(id))
            .max_by_key(|(id, _, role)| {
                let d = dist(*id);
                if *role == prefer { d + d / 3 } else { d }
            })
            .map(|(id, c, _)| (*id, *c))
    };
    let rune = farthest(
        &|id| from_start.get(&id).copied().unwrap_or(0),
        Role::Arena,
        &[],
    )
    // Nothing but the start room and vaults: the rune waits at the start.
    .or(Some((start_id, start)));
    // ...which makes a floor with nothing to do. Roll another if allowed.
    if rune.is_some_and(|(id, _)| id == start_id) && floor.rerolls < 4 {
        reroll(&mut floor);
        return;
    }
    let from_rune = rune
        .map(|(_, at)| walkable.walk_distances(at))
        .unwrap_or_default();
    let exit = farthest(
        &|id| {
            let a = from_start.get(&id).copied().unwrap_or(0);
            let b = from_rune.get(&id).copied().unwrap_or(0);
            a.min(b)
        },
        Role::Hall,
        &rune.map(|r| vec![r.0]).unwrap_or_default(),
    );
    // A floor too small for two rooms past the start: the ladder sits by
    // the rune.
    let exit = exit.or(rune);

    if let Some((id, at)) = exit {
        floor.exit_room = Some(id);
        let at = walkable.nearest_floor(at).unwrap_or(at);
        commands.spawn((
            sheet.sprite(cell::LADDER, grid),
            Transform::from_translation(at.extend(3.0)),
            Ladder,
            FloorScoped,
        ));
    }
    if let Some((id, at)) = rune {
        floor.rune_room = Some(id);
        floor.rune_at = layout.get(id).map(|p| p.origin);
        let at = walkable.nearest_floor(at).unwrap_or(at);
        commands.spawn((
            {
                let mut sprite = sheet.sprite(cell::RUNE, grid);
                sprite.color = Color::srgb(0.5, 1.0, 1.0);
                sprite
            },
            Transform::from_translation(at.extend(4.0)),
            Rune,
            FloorScoped,
        ));
    }

    for mut transform in &mut player {
        let here = transform.translation.truncate();
        let at = walkable.nearest_floor(here).unwrap_or(start);
        transform.translation = at.extend(transform.translation.z);
    }
    floor.awaiting = false;
    floor.ready = true;
    info!(
        "floor ready: {} rooms, seed {}",
        layout.placed_count(),
        floor.seed
    );
}

fn track_visits(
    walkable: Res<Walkable>,
    mut floor: ResMut<Floor>,
    player: Query<&Transform, With<Player>>,
) {
    if !floor.ready {
        return;
    }
    for transform in &player {
        if let Some(id) = walkable.placement_at(transform.translation.truncate())
            && !floor.visited.contains(&id)
        {
            floor.visited.insert(id);
        }
    }
}

fn take_rune(
    mut commands: Commands,
    mut floor: ResMut<Floor>,
    walkable: Res<Walkable>,
    runes: Query<(Entity, &Transform), With<Rune>>,
    player: Query<&Transform, With<Player>>,
    mut toast: ResMut<Toast>,
) {
    let Ok(player) = player.single() else {
        return;
    };
    for (entity, rune) in &runes {
        if rune
            .translation
            .truncate()
            .distance(player.translation.truncate())
            < walkable.grid()
        {
            commands.entity(entity).try_despawn();
            floor.has_rune = true;
            toast.show("The rune hums. The ladder is open!".to_string());
        }
    }
}

fn use_ladder(
    mut floor: ResMut<Floor>,
    mut run: ResMut<Run>,
    walkable: Res<Walkable>,
    ladders: Query<&Transform, With<Ladder>>,
    player: Query<&Transform, With<Player>>,
    mut new_floor: MessageWriter<NewFloor>,
    mut toast: ResMut<Toast>,
    mut warned: Local<bool>,
) {
    if !floor.ready {
        return;
    }
    let Ok(player) = player.single() else {
        return;
    };
    let near = ladders.iter().any(|ladder| {
        ladder
            .translation
            .truncate()
            .distance(player.translation.truncate())
            < walkable.grid() * 0.8
    });
    if !near {
        *warned = false;
        return;
    }
    if !floor.has_rune {
        if !*warned {
            toast.show("The ladder is sealed. Find the rune!".to_string());
            *warned = true;
        }
        return;
    }
    run.depth += 1;
    run.hp = (run.hp + 1).min(run.max_hp);
    // Gold's one use: on the way down, rest to full health if you can pay.
    let rest = 8 * run.depth;
    if run.hp < run.max_hp && run.gold >= rest {
        run.gold -= rest;
        run.hp = run.max_hp;
        toast.show(format!("Paid {rest} gold to rest. Fully healed."));
    }
    floor.ready = false;
    new_floor.write(NewFloor);
}

fn pulse_ladder(time: Res<Time>, floor: Res<Floor>, mut ladders: Query<&mut Sprite, With<Ladder>>) {
    for mut sprite in &mut ladders {
        sprite.color = if floor.has_rune {
            let glow = 0.75 + 0.25 * (time.elapsed_secs() * 5.0).sin();
            Color::srgb(1.0, glow, 0.4)
        } else {
            Color::srgb(0.45, 0.45, 0.5)
        };
    }
}
