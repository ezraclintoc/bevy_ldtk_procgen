//! The player, the monsters, and everything that hurts or helps them.
//!
//! Monsters are spawned into a room when the library reports it spawned
//! (`RoomSpawned`), from that room's saved [`RoomState`], and are removed when
//! their room is culled. Killing one marks it dead in the state, so it is
//! gone for good however often the room comes and goes.

use bevy::prelude::*;
use bevy_ecs_ldtk::prelude::*;
use bevy_ldtk_procgen::prelude::*;
use rand::rngs::SmallRng;
use rand::{RngExt, SeedableRng};

use crate::Screen;
use crate::floor::{Floor, FloorScoped, RoomState, Run};
use crate::hud::Toast;
use crate::level::{Role, Rooms, Walkable, open_tiles};
use crate::sheet::{Sheet, cell};

/// Player speed, in tiles per second.
const PLAYER_SPEED: f32 = 5.5;
/// Player half-size, as a fraction of a tile.
const PLAYER_HALF: f32 = 0.34;
const SWING_COOLDOWN: f32 = 0.32;
const SWING_TIME: f32 = 0.14;
/// Sword reach and hit radius, in tiles.
const SWING_REACH: f32 = 0.95;
const SWING_RADIUS: f32 = 0.85;
const DASH_TIME: f32 = 0.16;
const DASH_SPEED: f32 = 3.2;
const DASH_COOLDOWN: f32 = 0.7;
const HURT_IFRAMES: f32 = 1.0;

const Z_PICKUP: f32 = 5.0;
const Z_ENEMY: f32 = 8.0;
const Z_PLAYER: f32 = 10.0;
const Z_SWORD: f32 = 11.0;

#[derive(Component, Default)]
pub(crate) struct Player {
    facing: Vec2,
    swing_cooldown: f32,
    dash: f32,
    dash_cooldown: f32,
    dash_dir: Vec2,
    iframes: f32,
    knock: Vec2,
}

/// The monster roster. Deeper floors add the later ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Slime,
    Bat,
    Spider,
    Wizard,
    Ghost,
    Cyclops,
}

struct Stats {
    cell: usize,
    hp: i32,
    /// Tiles per second.
    speed: f32,
    damage: i32,
    /// Tiles.
    sight: f32,
    /// Fraction of a tile.
    half: f32,
}

impl Kind {
    fn stats(self) -> Stats {
        let s = |cell, hp, speed, damage, sight, half| Stats {
            cell,
            hp,
            speed,
            damage,
            sight,
            half,
        };
        match self {
            Kind::Slime => s(cell::SLIME, 2, 1.8, 1, 6.0, 0.32),
            Kind::Bat => s(cell::BAT, 1, 4.2, 1, 7.0, 0.28),
            Kind::Spider => s(cell::SPIDER, 2, 2.4, 1, 7.0, 0.32),
            Kind::Wizard => s(cell::WIZARD, 3, 1.6, 1, 9.0, 0.32),
            Kind::Ghost => s(cell::GHOST, 3, 1.5, 1, 8.0, 0.32),
            Kind::Cyclops => s(cell::CYCLOPS, 9, 1.4, 2, 7.0, 0.42),
        }
    }

    /// The kinds that can appear at `depth`, with how common each is.
    fn roster(depth: u32) -> Vec<(Kind, f32)> {
        // Each kind arrives rare and grows common, so no floor is a wall.
        let ramp = |from: u32, full: f32| {
            let steps = depth.saturating_sub(from) as f32;
            (full * (0.4 + 0.3 * steps)).min(full)
        };
        let mut out = vec![
            (Kind::Slime, 3.0),
            (Kind::Bat, 2.0),
            (Kind::Spider, ramp(1, 2.0)),
        ];
        if depth >= 2 {
            out.push((Kind::Wizard, ramp(2, 1.5)));
        }
        if depth >= 3 {
            out.push((Kind::Ghost, ramp(3, 1.0)));
        }
        if depth >= 5 {
            out.push((Kind::Cyclops, ramp(5, 0.6)));
        }
        out
    }
}

#[derive(Component)]
pub(crate) struct Enemy {
    kind: Kind,
    hp: i32,
    /// The room entity this monster lives in; it goes when that does.
    home: Entity,
    /// The room's placement origin and this monster's slot in its state.
    room: TilePos,
    slot: usize,
    timer: f32,
    cooldown: f32,
    lunge: Vec2,
    knock: Vec2,
    flash: f32,
    wander: Vec2,
}

#[derive(Component)]
struct Bolt {
    velocity: Vec2,
    life: f32,
}

#[derive(Component)]
struct Swing {
    life: f32,
    hit: Vec<Entity>,
}

#[derive(Component, Clone, Copy)]
enum Pickup {
    Coin(u32),
    Heart,
}

#[derive(Component)]
struct Chest {
    room: TilePos,
    open: bool,
}

pub(crate) fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn_player)
        // Populate in PostUpdate: by then every room entity the generator
        // spawned in Update exists, so a `RoomSpawned` can be checked
        // against it. Orphans are despawned in Update, never PostUpdate:
        // Bevy's sprite renderer queues inserts on new sprites there, and
        // despawning one first would fail that insert.
        .add_systems(
            PostUpdate,
            populate_rooms
                .run_if(in_state(GenerationState::Ready))
                .before(TransformSystems::Propagate),
        )
        .add_systems(
            Update,
            despawn_orphans.run_if(in_state(GenerationState::Ready)),
        )
        .add_systems(
            Update,
            (
                player_control,
                swing_sword,
                enemy_ai,
                move_bolts,
                hurt_player,
                collect_pickups,
                open_chests,
            )
                .chain()
                .run_if(in_state(Screen::Playing).and_then(floor_ready)),
        )
        .add_systems(Update, animate.run_if(in_state(GenerationState::Ready)))
        .add_systems(OnEnter(Screen::Playing), reset_player)
        .add_systems(
            PostUpdate,
            camera_follow.before(TransformSystems::Propagate),
        );
}

fn floor_ready(floor: Res<Floor>) -> bool {
    floor.ready
}

fn spawn_player(mut commands: Commands, sheet: Res<Sheet>) {
    // The sprite size is fixed up to the grid once the catalog loads (see
    // `animate`); 16 is only the first frame's guess.
    commands.spawn((
        sheet.sprite(cell::KNIGHT, 16.0),
        Transform::from_xyz(0.0, 0.0, Z_PLAYER),
        Player {
            facing: Vec2::X,
            ..default()
        },
        // Generation and culling follow the player.
        GenerationAnchor,
    ));
}

fn reset_player(mut player: Query<&mut Player>) {
    for mut player in &mut player {
        *player = Player {
            facing: Vec2::X,
            ..default()
        };
    }
}

fn camera_follow(
    time: Res<Time>,
    player: Query<&Transform, (With<Player>, Without<Camera>)>,
    mut camera: Query<&mut Transform, (With<Camera>, Without<Player>)>,
) {
    let Ok(target) = player.single() else {
        return;
    };
    let t = 1.0 - (-12.0 * time.delta_secs()).exp();
    for mut transform in &mut camera {
        let z = transform.translation.z;
        let to = target.translation.truncate();
        let from = transform.translation.truncate();
        // Snap across a floor change instead of gliding over the void.
        let next = if from.distance(to) > 400.0 {
            to
        } else {
            from.lerp(to, t)
        };
        transform.translation = next.extend(z);
    }
}

fn direction(
    keys: &ButtonInput<KeyCode>,
    up: KeyCode,
    down: KeyCode,
    left: KeyCode,
    right: KeyCode,
) -> Vec2 {
    let mut d = Vec2::ZERO;
    if keys.pressed(up) {
        d.y += 1.0;
    }
    if keys.pressed(down) {
        d.y -= 1.0;
    }
    if keys.pressed(left) {
        d.x -= 1.0;
    }
    if keys.pressed(right) {
        d.x += 1.0;
    }
    d.normalize_or_zero()
}

fn player_control(
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    walkable: Res<Walkable>,
    sheet: Res<Sheet>,
    mut player: Query<(&mut Player, &mut Transform, &mut Sprite)>,
    mut commands: Commands,
) {
    let Ok((mut player, mut transform, mut sprite)) = player.single_mut() else {
        return;
    };
    let dt = time.delta_secs();
    let grid = walkable.grid();
    player.swing_cooldown -= dt;
    player.dash_cooldown -= dt;
    player.iframes -= dt;

    let walk = direction(
        &keys,
        KeyCode::KeyW,
        KeyCode::KeyS,
        KeyCode::KeyA,
        KeyCode::KeyD,
    );
    let aim = direction(
        &keys,
        KeyCode::ArrowUp,
        KeyCode::ArrowDown,
        KeyCode::ArrowLeft,
        KeyCode::ArrowRight,
    );
    if aim != Vec2::ZERO {
        player.facing = aim;
    } else if walk != Vec2::ZERO {
        player.facing = walk;
    }
    if player.facing.x.abs() > 0.1 {
        sprite.flip_x = player.facing.x < 0.0;
    }

    let dash_pressed =
        keys.any_just_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight, KeyCode::KeyK]);
    if dash_pressed && player.dash_cooldown <= 0.0 {
        player.dash = DASH_TIME;
        player.dash_cooldown = DASH_COOLDOWN;
        player.dash_dir = if walk == Vec2::ZERO {
            player.facing
        } else {
            walk
        };
    }

    let mut velocity = walk * PLAYER_SPEED * grid;
    if player.dash > 0.0 {
        player.dash -= dt;
        velocity = player.dash_dir * PLAYER_SPEED * DASH_SPEED * grid;
    }
    velocity += player.knock;
    player.knock *= (1.0 - 10.0 * dt).max(0.0);

    let half = Vec2::splat(PLAYER_HALF * grid);
    let pos = walkable.slide(transform.translation.truncate(), half, velocity * dt);
    transform.translation = pos.extend(Z_PLAYER);

    let swing = keys.any_just_pressed([
        KeyCode::Space,
        KeyCode::KeyJ,
        KeyCode::ArrowUp,
        KeyCode::ArrowDown,
        KeyCode::ArrowLeft,
        KeyCode::ArrowRight,
    ]) || (aim != Vec2::ZERO && player.swing_cooldown <= -0.15);
    if swing && player.swing_cooldown <= 0.0 {
        player.swing_cooldown = SWING_COOLDOWN;
        let at = pos + player.facing * SWING_REACH * grid;
        let angle = player.facing.to_angle() - std::f32::consts::FRAC_PI_2;
        commands.spawn((
            sheet.sprite(cell::SWORD, grid),
            Transform::from_translation(at.extend(Z_SWORD))
                .with_rotation(Quat::from_rotation_z(angle)),
            Swing {
                life: SWING_TIME,
                hit: Vec::new(),
            },
            FloorScoped,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn swing_sword(
    time: Res<Time>,
    walkable: Res<Walkable>,
    sheet: Res<Sheet>,
    mut run: ResMut<Run>,
    mut floor: ResMut<Floor>,
    player: Query<&Transform, (With<Player>, Without<Enemy>, Without<Swing>)>,
    mut swings: Query<(Entity, &mut Swing, &Transform), Without<Enemy>>,
    mut enemies: Query<(Entity, &mut Enemy, &Transform)>,
    mut commands: Commands,
) {
    let grid = walkable.grid();
    let Ok(player) = player.single() else {
        return;
    };
    let from = player.translation.truncate();
    for (entity, mut swing, transform) in &mut swings {
        swing.life -= time.delta_secs();
        if swing.life <= 0.0 {
            commands.entity(entity).try_despawn();
            continue;
        }
        let at = transform.translation.truncate();
        for (enemy_entity, mut enemy, enemy_tf) in &mut enemies {
            if swing.hit.contains(&enemy_entity) {
                continue;
            }
            let epos = enemy_tf.translation.truncate();
            let reach = (SWING_RADIUS + enemy.kind.stats().half) * grid;
            if epos.distance(at) > reach {
                continue;
            }
            swing.hit.push(enemy_entity);
            enemy.hp -= run.sword;
            enemy.flash = 0.12;
            enemy.knock = (epos - from).normalize_or_zero() * 9.0 * grid;
            enemy.lunge = Vec2::ZERO;
            if enemy.hp <= 0 {
                commands.entity(enemy_entity).try_despawn();
                run.kills += 1;
                if let Some(state) = floor.rooms.get_mut(&enemy.room)
                    && let Some(slot) = state.enemies.get_mut(enemy.slot)
                {
                    slot.2 = false;
                }
                drop_loot(
                    &mut commands,
                    &sheet,
                    epos,
                    grid,
                    run.depth,
                    // Per floor, room and monster: the same seed drops the same loot.
                    floor.seed ^ room_salt(enemy.room) ^ (enemy.slot as u64 + 1),
                );
            }
        }
    }
}

fn drop_loot(commands: &mut Commands, sheet: &Sheet, at: Vec2, grid: f32, depth: u32, salt: u64) {
    let mut rng = SmallRng::seed_from_u64(salt ^ u64::from(depth));
    let roll: f32 = rng.random();
    let pickup = if roll < 0.12 {
        Some(Pickup::Heart)
    } else if roll < 0.55 {
        Some(Pickup::Coin(1 + depth / 2))
    } else {
        None
    };
    if let Some(pickup) = pickup {
        spawn_pickup(commands, sheet, at, grid, pickup);
    }
}

fn spawn_pickup(commands: &mut Commands, sheet: &Sheet, at: Vec2, grid: f32, pickup: Pickup) {
    let (index, size) = match pickup {
        Pickup::Coin(_) => (cell::COIN, 0.7),
        Pickup::Heart => (cell::HEART, 0.8),
    };
    let mut sprite = sheet.sprite(index, grid * size);
    if matches!(pickup, Pickup::Coin(_)) {
        sprite.color = Color::srgb(1.0, 0.85, 0.3);
    }
    commands.spawn((
        sprite,
        Transform::from_translation(at.extend(Z_PICKUP)),
        pickup,
        FloorScoped,
    ));
}

/// Rooms that spawn before the floor is finished wait here: until then the
/// game doesn't know which room holds the rune, and that one is guarded.
#[derive(Default)]
struct Pending(Vec<RoomSpawned>);

/// Fills each room as it spawns, from its saved state, creating that state
/// the first time the room is seen.
#[allow(clippy::too_many_arguments)]
fn populate_rooms(
    mut spawned: MessageReader<RoomSpawned>,
    mut pending: Local<Pending>,
    rooms_alive: Query<(), With<LevelSet>>,
    generated: Res<GenerationSeed>,
    catalog: Res<CatalogRes>,
    rooms: Res<Rooms>,
    run: Res<Run>,
    sheet: Res<Sheet>,
    mut floor: ResMut<Floor>,
    mut commands: Commands,
) {
    let grid = catalog.grid_size() as f32;
    // Only rooms of the dungeon this floor asked for: `Regenerate` replaces
    // the seed and the rooms in one step, so the seed tells old from new.
    if generated.0 != floor.seed {
        pending.0.clear();
        spawned.clear();
        return;
    }
    pending.0.extend(spawned.read().copied());
    if !floor.ready {
        return;
    }
    for event in std::mem::take(&mut pending.0) {
        // Culled again before the floor was ready.
        if !rooms_alive.contains(event.entity) {
            continue;
        }
        let Some(def) = catalog.get(event.room) else {
            continue;
        };
        let role = rooms.role(event.room);
        let seed = floor.seed;
        let guarded = floor.rune_at == Some(event.at);
        let state = floor.rooms.entry(event.at).or_insert_with(|| {
            let grid_of = rooms.grid(event.room);
            let tiles = |clearance| {
                grid_of
                    .map(|g| open_tiles(g, def, event.at, clearance))
                    .unwrap_or_default()
            };
            let spots = Spots {
                walk: tiles(0),
                wide: tiles(1),
            };
            new_room_state(&spots, role, guarded, run.depth, seed, event.at, grid)
        });
        for (slot, &(kind, at, alive)) in state.enemies.iter().enumerate() {
            if !alive {
                continue;
            }
            let stats = kind.stats();
            let mut sprite = sheet.sprite(stats.cell, grid);
            if kind == Kind::Ghost {
                sprite.color = Color::srgba(1.0, 1.0, 1.0, 0.8);
            }
            let bonus = (run.depth as i32 - 1) / 3;
            commands.spawn((
                sprite,
                Transform::from_translation(at.extend(Z_ENEMY)),
                Enemy {
                    kind,
                    hp: stats.hp + bonus,
                    home: event.entity,
                    room: event.at,
                    slot,
                    timer: slot as f32 * 0.37,
                    cooldown: 1.0,
                    lunge: Vec2::ZERO,
                    knock: Vec2::ZERO,
                    flash: 0.0,
                    wander: Vec2::ZERO,
                },
                FloorScoped,
            ));
        }
        if let Some((at, open)) = state.chest {
            commands.spawn((
                sheet.sprite(if open { cell::CHEST_OPEN } else { cell::CHEST }, grid),
                Transform::from_translation(at.extend(Z_PICKUP)),
                Chest {
                    room: event.at,
                    open,
                },
                ChildOf(event.entity),
                // A child of the room, positioned in world space: undo the
                // room entity's own translation.
                RoomLocal(at),
            ));
        }
    }
}

/// A world position for an entity parented to a room entity; `animate`
/// converts it to the local transform once the parent's is known.
#[derive(Component)]
struct RoomLocal(Vec2);

/// Mixes a placement origin into a seed, so each room rolls its own dice.
fn room_salt(at: TilePos) -> u64 {
    (i64::from(at.x) as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (i64::from(at.y) as u64).rotate_left(29)
}

/// Where things can go in a room: anywhere that walks, or with room around
/// it (a chest must not plug a corridor).
struct Spots {
    walk: Vec<IVec2>,
    wide: Vec<IVec2>,
}

fn new_room_state(
    spots: &Spots,
    role: Role,
    guarded: bool,
    depth: u32,
    seed: u64,
    at: TilePos,
    grid: f32,
) -> RoomState {
    let mut rng = SmallRng::seed_from_u64(seed ^ room_salt(at));
    let centre = |tile: IVec2| (tile.as_vec2() + 0.5) * grid;
    let pick = |rng: &mut SmallRng, from: &mut Vec<IVec2>| -> Option<IVec2> {
        if from.is_empty() {
            return None;
        }
        let i = rng.random_range(0..from.len());
        Some(from.swap_remove(i))
    };
    // The chest first, from the roomy spots; monsters then avoid its tile.
    let mut wide = spots.wide.clone();
    let chest = if role == Role::Vault {
        pick(&mut rng, &mut wide)
    } else {
        None
    };
    let mut walk: Vec<IVec2> = spots
        .walk
        .iter()
        .copied()
        .filter(|t| Some(*t) != chest)
        .collect();

    let depth_n = depth as usize;
    let count = match role {
        Role::Spawn => 0,
        // Corridors: roughly every other one on depth 1, nearly all deeper.
        Role::Hall => {
            usize::from(rng.random::<f32>() < (0.45 + 0.06 * depth as f32).min(0.85))
                + usize::from(depth >= 4 && rng.random::<f32>() < 0.25)
        }
        Role::Arena => 2 + rng.random_range(0..=(1 + depth_n / 2).min(4)),
        Role::Vault => 1 + depth_n / 3,
    } + if guarded { 3 + depth_n / 2 } else { 0 };
    let roster = Kind::roster(depth);
    let total: f32 = roster.iter().map(|(_, w)| w).sum();
    let mut enemies = Vec::new();
    for _ in 0..count {
        let Some(tile) = pick(&mut rng, &mut walk) else {
            break;
        };
        let mut roll = rng.random_range(0.0..total.max(f32::EPSILON));
        let mut kind = Kind::Slime;
        for &(k, w) in &roster {
            if roll < w {
                kind = k;
                break;
            }
            roll -= w;
        }
        enemies.push((kind, centre(tile), true));
    }
    RoomState {
        enemies,
        chest: chest.map(|t| (centre(t), false)),
    }
}

/// Monsters whose room was culled leave with it; their state says they're
/// still alive, so they come back when it does.
fn despawn_orphans(
    rooms: Query<(), With<LevelSet>>,
    enemies: Query<(Entity, &Enemy)>,
    mut commands: Commands,
) {
    for (entity, enemy) in &enemies {
        if !rooms.contains(enemy.home) {
            commands.entity(entity).try_despawn();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn enemy_ai(
    time: Res<Time>,
    walkable: Res<Walkable>,
    sheet: Res<Sheet>,
    player: Query<&Transform, (With<Player>, Without<Enemy>)>,
    mut enemies: Query<(&mut Enemy, &mut Transform, &mut Sprite)>,
    mut commands: Commands,
) {
    let Ok(player) = player.single() else {
        return;
    };
    let target = player.translation.truncate();
    let dt = time.delta_secs();
    let grid = walkable.grid();
    let now = time.elapsed_secs();
    for (mut enemy, mut transform, mut sprite) in &mut enemies {
        let stats = enemy.kind.stats();
        let pos = transform.translation.truncate();
        let to = target - pos;
        let dist = to.length();
        let dir = to.normalize_or_zero();
        let ghost = enemy.kind == Kind::Ghost;
        let sees = dist < stats.sight * grid && (ghost || walkable.line_clear(pos, target));
        enemy.timer += dt;
        enemy.cooldown -= dt;
        let speed = stats.speed * grid;

        let mut velocity = match (enemy.kind, sees) {
            (_, false) => {
                if enemy.timer > 1.5 {
                    enemy.timer = 0.0;
                    let a = (pos.x * 12.9898 + pos.y * 78.233 + now).sin() * 43_758.547;
                    enemy.wander = Vec2::from_angle(a) * 0.35;
                }
                enemy.wander * speed
            }
            (Kind::Slime, true) => dir * speed * (enemy.timer * 7.0).sin().abs() * 1.6,
            (Kind::Bat, true) => {
                let wobble = Vec2::new(-dir.y, dir.x) * (enemy.timer * 9.0).sin() * 0.9;
                (dir + wobble).normalize_or_zero() * speed
            }
            (Kind::Spider, true) => {
                if enemy.lunge != Vec2::ZERO {
                    enemy.lunge * speed * 3.5
                } else if dist < 3.5 * grid && enemy.cooldown <= 0.0 {
                    enemy.lunge = dir;
                    enemy.cooldown = 1.4;
                    enemy.timer = 0.0;
                    dir * speed * 3.5
                } else {
                    dir * speed * 0.6
                }
            }
            (Kind::Wizard, true) => {
                if enemy.cooldown <= 0.0 {
                    enemy.cooldown = 1.8;
                    let mut bolt = sheet.sprite(cell::BOLT, grid * 0.7);
                    bolt.color = Color::srgb(0.7, 0.5, 1.0);
                    commands.spawn((
                        bolt,
                        Transform::from_translation((pos + dir * grid * 0.6).extend(Z_SWORD)),
                        Bolt {
                            velocity: dir * 5.5 * grid,
                            life: 3.0,
                        },
                        FloorScoped,
                    ));
                }
                if dist < 3.5 * grid {
                    -dir * speed
                } else if dist > 6.0 * grid {
                    dir * speed
                } else {
                    Vec2::new(-dir.y, dir.x) * speed * 0.5
                }
            }
            (Kind::Ghost, true) => dir * speed,
            (Kind::Cyclops, true) => {
                if enemy.lunge != Vec2::ZERO {
                    enemy.lunge * speed * 3.0
                } else if dist < 3.0 * grid && enemy.cooldown <= 0.0 {
                    // Wind up, then charge.
                    enemy.cooldown = 2.2;
                    enemy.timer = -0.45;
                    Vec2::ZERO
                } else if enemy.timer < 0.0 {
                    if enemy.timer + dt >= 0.0 {
                        enemy.lunge = dir;
                        enemy.timer = 0.0;
                    }
                    Vec2::ZERO
                } else {
                    dir * speed
                }
            }
        };
        if enemy.lunge != Vec2::ZERO && enemy.timer > 0.35 {
            enemy.lunge = Vec2::ZERO;
        }
        velocity += enemy.knock;
        enemy.knock *= (1.0 - 9.0 * dt).max(0.0);

        let half = Vec2::splat(stats.half * grid);
        let next = if ghost {
            pos + velocity * dt
        } else {
            walkable.slide(pos, half, velocity * dt)
        };
        if !ghost && next.distance(pos + velocity * dt) > 0.01 {
            // Ran into a wall: stop lunging.
            enemy.lunge = Vec2::ZERO;
        }
        transform.translation = next.extend(Z_ENEMY);
        if velocity.x.abs() > 0.1 {
            sprite.flip_x = velocity.x < 0.0;
        }
        enemy.flash -= dt;
        let base = if ghost { 0.6 } else { 1.0 };
        sprite.color = if enemy.flash > 0.0 {
            Color::srgba(1.0, 0.3, 0.3, base)
        } else if enemy.kind == Kind::Cyclops && enemy.timer < 0.0 {
            Color::srgba(1.0, 0.6, 0.6, base)
        } else {
            Color::srgba(1.0, 1.0, 1.0, base)
        };
    }
}

fn move_bolts(
    time: Res<Time>,
    walkable: Res<Walkable>,
    mut bolts: Query<(Entity, &mut Bolt, &mut Transform)>,
    mut commands: Commands,
) {
    for (entity, mut bolt, mut transform) in &mut bolts {
        bolt.life -= time.delta_secs();
        let next = transform.translation.truncate() + bolt.velocity * time.delta_secs();
        if bolt.life <= 0.0 || walkable.solid_tile(walkable.tile_of(next)) {
            commands.entity(entity).try_despawn();
            continue;
        }
        transform.translation = next.extend(transform.translation.z);
        transform.rotate_z(10.0 * time.delta_secs());
    }
}

#[allow(clippy::too_many_arguments)]
fn hurt_player(
    walkable: Res<Walkable>,
    mut run: ResMut<Run>,
    mut player: Query<(&mut Player, &Transform)>,
    enemies: Query<(&Enemy, &Transform), Without<Player>>,
    bolts: Query<(Entity, &Transform), (With<Bolt>, Without<Player>)>,
    mut next: ResMut<NextState<Screen>>,
    mut commands: Commands,
) {
    let Ok((mut player, transform)) = player.single_mut() else {
        return;
    };
    if player.iframes > 0.0 || player.dash > 0.0 {
        return;
    }
    let grid = walkable.grid();
    let pos = transform.translation.truncate();
    let mut hit: Option<(i32, Vec2)> = None;
    for (enemy, etf) in &enemies {
        let epos = etf.translation.truncate();
        let reach = (PLAYER_HALF + enemy.kind.stats().half) * grid * 0.9;
        if (epos - pos).abs().max_element() < reach {
            hit = Some((enemy.kind.stats().damage, pos - epos));
            break;
        }
    }
    if hit.is_none() {
        for (entity, btf) in &bolts {
            let bpos = btf.translation.truncate();
            if bpos.distance(pos) < PLAYER_HALF * grid + grid * 0.2 {
                commands.entity(entity).try_despawn();
                hit = Some((1, pos - bpos));
                break;
            }
        }
    }
    let Some((damage, away)) = hit else {
        return;
    };
    run.hp -= damage;
    player.iframes = HURT_IFRAMES;
    player.knock = away.normalize_or_zero() * 10.0 * grid;
    if run.hp <= 0 {
        next.set(Screen::GameOver);
    }
}

fn collect_pickups(
    walkable: Res<Walkable>,
    mut run: ResMut<Run>,
    player: Query<&Transform, With<Player>>,
    pickups: Query<(Entity, &Pickup, &Transform), Without<Player>>,
    mut commands: Commands,
) {
    let Ok(player) = player.single() else {
        return;
    };
    let pos = player.translation.truncate();
    for (entity, pickup, transform) in &pickups {
        if transform.translation.truncate().distance(pos) > walkable.grid() * 0.8 {
            continue;
        }
        match *pickup {
            Pickup::Coin(n) => {
                run.gold += n;
                run.looted += n;
            }
            Pickup::Heart => {
                if run.hp >= run.max_hp {
                    continue;
                }
                run.hp += 1;
            }
        }
        commands.entity(entity).try_despawn();
    }
}

#[allow(clippy::too_many_arguments)]
fn open_chests(
    walkable: Res<Walkable>,
    sheet: Res<Sheet>,
    mut run: ResMut<Run>,
    mut floor: ResMut<Floor>,
    mut toast: ResMut<Toast>,
    player: Query<&Transform, With<Player>>,
    mut chests: Query<(&mut Chest, &mut Sprite, &GlobalTransform)>,
    mut commands: Commands,
) {
    let Ok(player) = player.single() else {
        return;
    };
    let grid = walkable.grid();
    let pos = player.translation.truncate();
    for (mut chest, mut sprite, transform) in &mut chests {
        let at = transform.translation().truncate();
        if chest.open || at.distance(pos) > grid {
            continue;
        }
        chest.open = true;
        if let Some(atlas) = sprite.texture_atlas.as_mut() {
            atlas.index = cell::CHEST_OPEN;
        }
        if let Some(state) = floor.rooms.get_mut(&chest.room)
            && let Some(c) = state.chest.as_mut()
        {
            c.1 = true;
        }
        let gold = 8 + 6 * run.depth;
        run.gold += gold;
        run.looted += gold;
        let mut rng = SmallRng::seed_from_u64(floor.seed ^ room_salt(chest.room) ^ 0xC4E5);
        let roll: f32 = rng.random();
        let message = if roll < 0.35 {
            run.sword += 1;
            format!("+{gold} gold, and a sharper sword! (damage {})", run.sword)
        } else if roll < 0.65 && run.max_hp < 9 {
            run.max_hp += 1;
            run.hp += 1;
            format!("+{gold} gold, and a heart container!")
        } else {
            spawn_pickup(
                &mut commands,
                &sheet,
                at - Vec2::Y * grid,
                grid,
                Pickup::Heart,
            );
            format!("+{gold} gold")
        };
        toast.show(message);
    }
}

/// Keeps sprites at the map's grid size, flashes the player while hurt,
/// and places room-parented things in world space.
fn animate(
    time: Res<Time>,
    catalog: Res<CatalogRes>,
    mut player: Query<(&Player, &mut Sprite)>,
    mut local: Query<(&RoomLocal, &ChildOf, &mut Transform)>,
    parents: Query<&GlobalTransform>,
) {
    let grid = catalog.grid_size() as f32;
    for (player, mut sprite) in &mut player {
        sprite.custom_size = Some(Vec2::splat(grid));
        let blink = player.iframes > 0.0 && (time.elapsed_secs() * 20.0).sin() > 0.0;
        sprite.color = if blink {
            Color::srgba(1.0, 0.5, 0.5, 0.5)
        } else if player.dash > 0.0 {
            Color::srgb(0.7, 0.9, 1.0)
        } else {
            Color::WHITE
        };
    }
    for (room_local, child_of, mut transform) in &mut local {
        if let Ok(parent) = parents.get(child_of.parent()) {
            let local = room_local.0 - parent.translation().truncate();
            transform.translation = local.extend(transform.translation.z);
        }
    }
}
