//! Level geometry: which tiles are walls, which rooms are what, and movement
//! against them.
//!
//! Collision doesn't use spawned wall entities at all. Every room's walls are
//! read once from its LDtk `IntGrid` (value 1 on any IntGrid layer), and when
//! a floor is complete its walkable tiles are stamped into one map from the
//! Layout. That map exists for rooms that aren't spawned yet, costs one hash
//! lookup per tile, and is exactly what the player sees, because it comes from
//! the same data the tilemaps do.

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;
use bevy_ecs_ldtk::ldtk::Level;
use bevy_ecs_ldtk::prelude::*;
use bevy_ldtk_procgen::prelude::*;

/// One room's walls, row-major from the top row (LDtk's order).
#[derive(Debug, Clone)]
pub(crate) struct RoomGrid {
    width: u32,
    height: u32,
    solid: Vec<bool>,
}

impl RoomGrid {
    /// Whether the tile `local` tiles from the room's min (bottom-left)
    /// corner, y up, is a wall. Out of bounds counts as wall.
    pub(crate) fn solid(&self, local: IVec2) -> bool {
        let (Ok(x), Ok(y_up)) = (u32::try_from(local.x), u32::try_from(local.y)) else {
            return true;
        };
        if x >= self.width || y_up >= self.height {
            return true;
        }
        let row = self.height - 1 - y_up;
        let index = (row * self.width + x) as usize;
        self.solid.get(index).copied().unwrap_or(true)
    }
}

/// What a room is *for*, decided by the game. The library gives rooms no
/// meaning; this reads it off size, door count and name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// A `Room_Spawn_*` level: where each floor begins. Never has enemies.
    Spawn,
    /// A dead end big enough to hide something in: holds a chest.
    Vault,
    /// A big room with several ways in: where fights happen.
    Arena,
    /// Everything else: corridors, corners, small junctions.
    Hall,
}

/// Per-room data the game derived from the project, by [`RoomId::index`].
#[derive(Resource, Default)]
pub(crate) struct Rooms {
    grids: Vec<Option<RoomGrid>>,
    roles: Vec<Role>,
}

impl Rooms {
    pub(crate) fn grid(&self, room: RoomId) -> Option<&RoomGrid> {
        self.grids.get(room.index()).and_then(Option::as_ref)
    }

    pub(crate) fn role(&self, room: RoomId) -> Role {
        self.roles.get(room.index()).copied().unwrap_or(Role::Hall)
    }

    pub(crate) fn is_loaded(&self) -> bool {
        !self.roles.is_empty()
    }
}

/// Smallest area, in tiles, for a room to be a vault or an arena.
const BIG_ROOM_TILES: u32 = 56;

fn role_of(def: &RoomDef) -> Role {
    let area = def.size.width * def.size.height;
    if def.identifier.starts_with("Room_Spawn") {
        Role::Spawn
    } else if area >= BIG_ROOM_TILES && def.doors.len() == 1 {
        Role::Vault
    } else if area >= BIG_ROOM_TILES {
        Role::Arena
    } else {
        Role::Hall
    }
}

fn grid_of(level: &Level) -> Option<RoomGrid> {
    let layers = level.layer_instances.as_ref()?;
    let walls = layers.iter().find(|layer| {
        layer.layer_instance_type == bevy_ecs_ldtk::ldtk::Type::IntGrid
            && layer.int_grid_csv.contains(&1)
    })?;
    let width = u32::try_from(walls.c_wid).ok()?;
    let height = u32::try_from(walls.c_hei).ok()?;
    Some(RoomGrid {
        width,
        height,
        solid: walls.int_grid_csv.iter().map(|&v| v == 1).collect(),
    })
}

/// Reads every room's walls and role once the catalog exists.
fn load_rooms(
    catalog: Res<CatalogRes>,
    projects: Res<Assets<LdtkProject>>,
    mut rooms: ResMut<Rooms>,
) {
    let Some((_, project)) = projects.iter().next() else {
        return;
    };
    let levels: HashMap<&str, &Level> = project
        .json_data()
        .levels
        .iter()
        .map(|level| (level.iid.as_str(), level))
        .collect();
    rooms.grids = catalog
        .iter()
        .map(|def| {
            levels
                .get(def.iid.as_str())
                .and_then(|level| grid_of(level))
        })
        .collect();
    rooms.roles = catalog.iter().map(role_of).collect();
    let missing = rooms.grids.iter().filter(|grid| grid.is_none()).count();
    if missing > 0 {
        warn!("{missing} rooms have no IntGrid wall layer; they will be solid");
    }
}

/// Every walkable tile of the current floor, and which placement it's in.
#[derive(Resource, Default)]
pub(crate) struct Walkable {
    tiles: HashMap<IVec2, PlacementId>,
    grid: f32,
}

impl Walkable {
    /// Stamps every room of a finished floor. `sealed` tiles (doors that lead
    /// nowhere) stay solid.
    pub(crate) fn build(
        layout: &Layout,
        catalog: &Catalog,
        rooms: &Rooms,
        sealed: &HashSet<IVec2>,
    ) -> Self {
        let mut tiles = HashMap::new();
        for (id, placement) in layout.iter() {
            let Some(def) = catalog.get(placement.room) else {
                continue;
            };
            let Some(grid) = rooms.grid(placement.room) else {
                continue;
            };
            let origin = IVec2::new(placement.origin.x, placement.origin.y);
            for y in 0..def.size.height {
                for x in 0..def.size.width {
                    let local = IVec2::new(x as i32, y as i32);
                    let tile = origin + local;
                    if !grid.solid(local) && !sealed.contains(&tile) {
                        tiles.insert(tile, id);
                    }
                }
            }
        }
        Self {
            tiles,
            grid: catalog.grid_size() as f32,
        }
    }

    pub(crate) fn grid(&self) -> f32 {
        self.grid
    }

    pub(crate) fn tile_of(&self, px: Vec2) -> IVec2 {
        (px / self.grid.max(1.0)).floor().as_ivec2()
    }

    pub(crate) fn tile_center(&self, tile: IVec2) -> Vec2 {
        (tile.as_vec2() + 0.5) * self.grid
    }

    /// How many steps it takes to walk from `from` into each room: a
    /// breadth-first flood over floor tiles. Rooms you can't reach are left
    /// out.
    pub(crate) fn walk_distances(&self, from: Vec2) -> HashMap<PlacementId, u32> {
        let start = self.tile_of(from);
        let mut best: HashMap<PlacementId, u32> = HashMap::new();
        let mut seen: HashSet<IVec2> = HashSet::from([start]);
        let mut queue = std::collections::VecDeque::from([(start, 0_u32)]);
        while let Some((tile, steps)) = queue.pop_front() {
            let Some(&id) = self.tiles.get(&tile) else {
                continue;
            };
            best.entry(id).or_insert(steps);
            for d in [IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y] {
                let next = tile + d;
                if self.tiles.contains_key(&next) && seen.insert(next) {
                    queue.push_back((next, steps + 1));
                }
            }
        }
        best
    }

    pub(crate) fn solid_tile(&self, tile: IVec2) -> bool {
        !self.tiles.contains_key(&tile)
    }

    /// The placement whose floor `px` is on.
    pub(crate) fn placement_at(&self, px: Vec2) -> Option<PlacementId> {
        self.tiles.get(&self.tile_of(px)).copied()
    }

    /// Whether a box centred on `center` touches no wall.
    pub(crate) fn box_free(&self, center: Vec2, half: Vec2) -> bool {
        let min = self.tile_of(center - half);
        let max = self.tile_of(center + half - Vec2::splat(0.001));
        (min.y..=max.y).all(|y| (min.x..=max.x).all(|x| !self.solid_tile(IVec2::new(x, y))))
    }

    /// Moves a box by `delta`, one axis at a time, stopping flush against
    /// walls and sliding along them.
    pub(crate) fn slide(&self, center: Vec2, half: Vec2, delta: Vec2) -> Vec2 {
        let mut pos = center;
        for axis in [0, 1] {
            let step = delta[axis];
            if step == 0.0 {
                continue;
            }
            let mut target = pos;
            target[axis] += step;
            if self.box_free(target, half) {
                pos = target;
                continue;
            }
            // Blocked: bisect for how far it can go.
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..8 {
                let mid = (lo + hi) / 2.0;
                let mut probe = pos;
                probe[axis] += step * mid;
                if self.box_free(probe, half) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            pos[axis] += step * lo;
        }
        pos
    }

    /// Whether nothing solid lies on the straight line from `a` to `b`.
    pub(crate) fn line_clear(&self, a: Vec2, b: Vec2) -> bool {
        let steps = ((b - a).length() / (self.grid * 0.25)).ceil().max(1.0) as u32;
        (0..=steps).all(|i| {
            let t = i as f32 / steps as f32;
            !self.solid_tile(self.tile_of(a.lerp(b, t)))
        })
    }

    /// The walkable tile nearest `px`, by tile distance.
    pub(crate) fn nearest_floor(&self, px: Vec2) -> Option<Vec2> {
        let here = self.tile_of(px);
        for radius in 0..12_i32 {
            let mut best: Option<IVec2> = None;
            for y in -radius..=radius {
                for x in -radius..=radius {
                    if x.abs().max(y.abs()) != radius {
                        continue;
                    }
                    let tile = here + IVec2::new(x, y);
                    if !self.solid_tile(tile)
                        && best.is_none_or(|b| {
                            (tile - here).length_squared() < (b - here).length_squared()
                        })
                    {
                        best = Some(tile);
                    }
                }
            }
            if let Some(tile) = best {
                return Some(self.tile_center(tile));
            }
        }
        None
    }
}

/// Interior tiles of a placed room: walkable, and with no wall in the 8
/// around them, so whatever stands there isn't wedged into a corner.
/// Floor tiles of a room, off its outer edge (where the doors are), with at
/// least `clearance` free tiles all round: 0 for anything that walks (2-wide
/// halls qualify), 1 for a chest that must not block a corridor.
pub(crate) fn open_tiles(
    grid: &RoomGrid,
    def: &RoomDef,
    origin: TilePos,
    clearance: i32,
) -> Vec<IVec2> {
    let origin = IVec2::new(origin.x, origin.y);
    let mut out = Vec::new();
    for y in 1..def.size.height as i32 - 1 {
        for x in 1..def.size.width as i32 - 1 {
            let local = IVec2::new(x, y);
            let r = clearance;
            let clear =
                (-r..=r).all(|dy| (-r..=r).all(|dx| !grid.solid(local + IVec2::new(dx, dy))));
            if clear {
                out.push(origin + local);
            }
        }
    }
    out
}

pub(crate) fn plugin(app: &mut App) {
    app.init_resource::<Rooms>()
        .init_resource::<Walkable>()
        .add_systems(OnEnter(GenerationState::Ready), load_rooms)
        // The project may finish loading its JSON a frame after the state
        // changes; retry until it has.
        .add_systems(
            Update,
            load_rooms.run_if(
                in_state(GenerationState::Ready).and_then(|rooms: Res<Rooms>| !rooms.is_loaded()),
            ),
        );
}
