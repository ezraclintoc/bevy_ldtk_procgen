//! Opt-in testing aids, all off unless an environment variable asks:
//!
//! - `TINY_DELVE_SHOTS=<dir>`: save a screenshot there every
//!   `TINY_DELVE_SHOT_EVERY` seconds (default 3).
//! - `TINY_DELVE_LOG=1`: print frame rate and run state every 2 s.
//! - `TINY_DELVE_AUTOPLAY=1`: a bot plays: it starts runs, fights what's
//!   near, fetches the rune and takes the ladder, pathing over the same
//!   walkable tiles the player collides with.
//!
//! None of this is part of the game; it exists so a run can be watched and
//! measured without a person at the keyboard.

use std::collections::{HashMap, VecDeque};

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::input::InputSystems;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use bevy_ldtk_procgen::prelude::*;

use crate::Screen;
use crate::actors::{Enemy, Player};
use crate::floor::{Floor, Ladder, Run, Rune};
use crate::level::Walkable;

pub(crate) fn plugin(app: &mut App) {
    let shots = std::env::var("TINY_DELVE_SHOTS").ok();
    let log = std::env::var_os("TINY_DELVE_LOG").is_some();
    let autoplay = std::env::var_os("TINY_DELVE_AUTOPLAY").is_some();
    if shots.is_some() || log {
        app.add_plugins(FrameTimeDiagnosticsPlugin::default());
    }
    if let Some(dir) = shots {
        let every = std::env::var("TINY_DELVE_SHOT_EVERY")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(3.0);
        let _ = std::fs::create_dir_all(&dir);
        app.insert_resource(Shots {
            dir,
            every,
            since: 0.0,
            n: 0,
        })
        .add_systems(Update, take_shots);
    }
    if log {
        app.add_systems(Update, log_state);
    }
    if autoplay {
        app.init_resource::<Bot>()
            .add_systems(PreUpdate, autoplay_keys.after(InputSystems));
    }
}

#[derive(Resource)]
struct Shots {
    dir: String,
    every: f32,
    since: f32,
    n: u32,
}

fn take_shots(time: Res<Time>, mut shots: ResMut<Shots>, mut commands: Commands) {
    shots.since += time.delta_secs();
    if shots.since < shots.every {
        return;
    }
    shots.since = 0.0;
    shots.n += 1;
    let path = format!("{}/shot-{:03}.png", shots.dir, shots.n);
    commands
        .spawn(Screenshot::primary_window())
        .observe(save_to_disk(path));
}

fn log_state(
    time: Res<Time>,
    diagnostics: Res<DiagnosticsStore>,
    run: Res<Run>,
    floor: Res<Floor>,
    layout: Res<LayoutRes>,
    screen: Res<State<Screen>>,
    enemies: Query<(), With<Enemy>>,
    marks: Query<(&Transform, Has<Rune>), Or<(With<Rune>, With<Ladder>)>>,
    player: Query<&Transform, With<Player>>,
    bot: Option<Res<Bot>>,
    mut since: Local<f32>,
) {
    *since += time.delta_secs();
    if *since < 2.0 {
        return;
    }
    *since = 0.0;
    let fps = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|d| d.smoothed())
        .unwrap_or(0.0);
    let worst = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FRAME_TIME)
        .and_then(|d| d.values().copied().reduce(f64::max))
        .unwrap_or(0.0);
    println!(
        "[delve] t={:.0}s fps={fps:.0} worst_frame={worst:.1}ms screen={:?} depth={} hp={}/{} gold={} kills={} rooms={} enemies={} rune={} ready={}",
        time.elapsed_secs(),
        screen.get(),
        run.depth,
        run.hp,
        run.max_hp,
        run.gold,
        run.kills,
        layout.placed_count(),
        enemies.iter().count(),
        floor.has_rune,
        floor.ready,
    );
    let at = |t: &Transform| t.translation.truncate().as_ivec2();
    let marks: Vec<String> = marks
        .iter()
        .map(|(t, rune)| format!("{}@{}", if rune { "rune" } else { "ladder" }, at(t)))
        .collect();
    println!(
        "[delve]   player@{:?} {} path={:?}",
        player.single().map(at).ok(),
        marks.join(" "),
        bot.map(|b| b.path.len()),
    );
}

#[derive(Resource, Default)]
struct Bot {
    held: Vec<KeyCode>,
    /// Next tile on the current path, and when it was planned.
    path: Vec<IVec2>,
    replan: f32,
    toggle: bool,
}

fn autoplay_keys(
    time: Res<Time>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut bot: ResMut<Bot>,
    screen: Res<State<Screen>>,
    floor: Res<Floor>,
    walkable: Res<Walkable>,
    player: Query<&Transform, With<Player>>,
    enemies: Query<&Transform, (With<Enemy>, Without<Player>)>,
    rune: Query<&Transform, (With<Rune>, Without<Player>)>,
    ladder: Query<&Transform, (With<Ladder>, Without<Player>)>,
) {
    for key in std::mem::take(&mut bot.held) {
        keys.release(key);
    }
    let mut hold = Vec::new();
    bot.toggle = !bot.toggle;
    if *screen.get() != Screen::Playing {
        // Tap Enter every other frame so it registers as a fresh press.
        if bot.toggle {
            hold.push(KeyCode::Enter);
        }
    } else if floor.ready
        && let Ok(me) = player.single()
    {
        let me = me.translation.truncate();
        let grid = walkable.grid().max(1.0);
        // Fight anything close and in sight.
        let foe = enemies
            .iter()
            .map(|t| t.translation.truncate())
            .filter(|p| p.distance(me) < grid * 2.2 && walkable.line_clear(me, *p))
            .min_by(|a, b| a.distance(me).total_cmp(&b.distance(me)));
        if let Some(foe) = foe {
            let d = foe - me;
            hold.push(if d.x.abs() > d.y.abs() {
                if d.x > 0.0 {
                    KeyCode::ArrowRight
                } else {
                    KeyCode::ArrowLeft
                }
            } else if d.y > 0.0 {
                KeyCode::ArrowUp
            } else {
                KeyCode::ArrowDown
            });
        }
        // Head for the rune, then the ladder.
        let goal = if floor.has_rune {
            ladder.iter().next()
        } else {
            rune.iter().next()
        }
        .map(|t| t.translation.truncate());
        bot.replan -= time.delta_secs();
        if let Some(goal) = goal {
            if bot.replan <= 0.0 || bot.path.is_empty() {
                bot.path = path(&walkable, walkable.tile_of(me), walkable.tile_of(goal));
                bot.replan = 0.5;
            }
            while let Some(&next) = bot.path.first() {
                if walkable.tile_center(next).distance(me) < grid * 0.35 {
                    bot.path.remove(0);
                } else {
                    break;
                }
            }
            let target = bot.path.first().map_or(goal, |t| walkable.tile_center(*t));
            let d = target - me;
            if d.x > grid * 0.15 {
                hold.push(KeyCode::KeyD);
            } else if d.x < -grid * 0.15 {
                hold.push(KeyCode::KeyA);
            }
            if d.y > grid * 0.15 {
                hold.push(KeyCode::KeyW);
            } else if d.y < -grid * 0.15 {
                hold.push(KeyCode::KeyS);
            }
        }
    }
    for &key in &hold {
        keys.press(key);
    }
    bot.held = hold;
}

/// Breadth-first over walkable tiles, 8-connected without cutting corners.
fn path(walkable: &Walkable, from: IVec2, to: IVec2) -> Vec<IVec2> {
    let mut came: HashMap<IVec2, IVec2> = HashMap::new();
    let mut queue = VecDeque::from([from]);
    came.insert(from, from);
    while let Some(at) = queue.pop_front() {
        if at == to || came.len() > 40_000 {
            break;
        }
        for d in [
            IVec2::X,
            IVec2::NEG_X,
            IVec2::Y,
            IVec2::NEG_Y,
            IVec2::new(1, 1),
            IVec2::new(1, -1),
            IVec2::new(-1, 1),
            IVec2::new(-1, -1),
        ] {
            let next = at + d;
            let corner_ok = d.x == 0
                || d.y == 0
                || (!walkable.solid_tile(at + IVec2::new(d.x, 0))
                    && !walkable.solid_tile(at + IVec2::new(0, d.y)));
            if !walkable.solid_tile(next) && corner_ok && !came.contains_key(&next) {
                came.insert(next, at);
                queue.push_back(next);
            }
        }
    }
    let mut out = Vec::new();
    let mut at = to;
    if !came.contains_key(&to) {
        return out;
    }
    while at != from {
        out.push(at);
        let Some(&prev) = came.get(&at) else {
            break;
        };
        at = prev;
    }
    out.reverse();
    out
}
