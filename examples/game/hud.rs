//! Hearts, gold, depth, the rune, a map of where you've been, and the title
//! and game-over screens.
//!
//! The map is drawn straight from the Layout: every placement the player has
//! stood in, at its origin and size. No room data is duplicated for it.

use bevy::prelude::*;
use bevy_ldtk_procgen::prelude::*;

use crate::Screen;
use crate::actors::Player;
use crate::floor::{Best, Floor, Run};
use crate::sheet::{Sheet, cell};

/// A message in the middle of the screen that fades out.
#[derive(Resource, Default)]
pub(crate) struct Toast {
    text: String,
    life: f32,
}

impl Toast {
    pub(crate) fn show(&mut self, text: String) {
        self.text = text;
        self.life = 2.5;
    }
}

#[derive(Component)]
struct Hearts;

#[derive(Component)]
struct Stats;

#[derive(Component)]
struct ToastText;

#[derive(Component)]
struct MapPanel;

#[derive(Component)]
struct Overlay;

/// Map panel size, logical px.
const MAP_SIZE: f32 = 170.0;

pub(crate) fn plugin(app: &mut App) {
    app.init_resource::<Toast>()
        .add_systems(Startup, spawn_hud)
        .add_systems(
            Update,
            (
                update_hearts,
                update_stats,
                update_toast,
                update_map,
                overlay_input,
            ),
        )
        .add_systems(OnEnter(Screen::Title), show_title)
        .add_systems(OnEnter(Screen::GameOver), show_game_over)
        .add_systems(OnExit(Screen::Title), clear_overlay)
        .add_systems(OnExit(Screen::GameOver), clear_overlay);
}

fn text(size: f32) -> (TextFont, TextColor) {
    (
        TextFont {
            font_size: FontSize::Px(size),
            ..default()
        },
        TextColor(Color::WHITE),
    )
}

fn spawn_hud(mut commands: Commands) {
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(10.0),
            left: Val::Px(10.0),
            column_gap: Val::Px(2.0),
            ..default()
        },
        Hearts,
    ));
    commands.spawn((
        Text::new(""),
        text(18.0),
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(46.0),
            left: Val::Px(10.0),
            padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.05, 0.04, 0.07, 0.7)),
        Stats,
    ));
    // A full-width row centres the toast; the toast itself is only as wide
    // as its text, so its dark backing hugs the words.
    commands
        .spawn(Node {
            position_type: PositionType::Absolute,
            top: Val::Percent(16.0),
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            ..default()
        })
        .with_child((
            Text::new(""),
            text(26.0),
            TextLayout::justify(Justify::Center),
            Node {
                padding: UiRect::axes(Val::Px(16.0), Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(Color::NONE),
            ToastText,
        ));
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(10.0),
            right: Val::Px(10.0),
            width: Val::Px(MAP_SIZE),
            height: Val::Px(MAP_SIZE),
            ..default()
        },
        BackgroundColor(Color::srgba(0.05, 0.04, 0.07, 0.8)),
        MapPanel,
    ));
}

/// Redraws the hearts when health changes.
fn update_hearts(
    run: Res<Run>,
    sheet: Res<Sheet>,
    hearts: Query<Entity, With<Hearts>>,
    mut commands: Commands,
    mut shown: Local<(i32, i32)>,
) {
    if *shown == (run.hp, run.max_hp) {
        return;
    }
    *shown = (run.hp, run.max_hp);
    let Ok(panel) = hearts.single() else {
        return;
    };
    commands.entity(panel).despawn_related::<Children>();
    for i in 0..run.max_hp {
        let mut icon = sheet.icon(if i < run.hp {
            cell::HEART
        } else {
            cell::BIG_HEART
        });
        if i >= run.hp {
            icon.color = Color::srgba(0.3, 0.3, 0.35, 0.8);
        }
        commands.spawn((
            icon,
            Node {
                width: Val::Px(28.0),
                height: Val::Px(28.0),
                ..default()
            },
            ChildOf(panel),
        ));
    }
}

fn update_stats(
    run: Res<Run>,
    floor: Res<Floor>,
    screen: Res<State<Screen>>,
    mut stats: Query<&mut Text, With<Stats>>,
) {
    let Ok(mut text) = stats.single_mut() else {
        return;
    };
    text.0 = if *screen.get() == Screen::Playing {
        format!(
            "Depth {}   Gold {}   Damage {}\nRune: {}",
            run.depth,
            run.gold,
            run.sword,
            if floor.has_rune {
                "found - find the ladder!"
            } else {
                "missing"
            }
        )
    } else {
        String::new()
    };
}

fn update_toast(
    time: Res<Time>,
    mut toast: ResMut<Toast>,
    mut text: Query<(&mut Text, &mut TextColor, &mut BackgroundColor), With<ToastText>>,
) {
    toast.life -= time.delta_secs();
    let Ok((mut text, mut color, mut backing)) = text.single_mut() else {
        return;
    };
    if toast.life <= 0.0 {
        text.0.clear();
        backing.0 = Color::NONE;
        return;
    }
    if text.0 != toast.text {
        text.0.clone_from(&toast.text);
    }
    let alpha = toast.life.min(1.0);
    color.0 = Color::srgba(1.0, 0.95, 0.8, alpha);
    backing.0 = Color::srgba(0.05, 0.04, 0.07, 0.75 * alpha);
}

/// Visited rooms, the rune and ladder once their room has been seen, and the
/// player. Rebuilt a few times a second; it's a few dozen nodes.
#[allow(clippy::too_many_arguments)]
fn update_map(
    time: Res<Time>,
    floor: Res<Floor>,
    layout: Res<LayoutRes>,
    catalog: Res<CatalogRes>,
    player: Query<&Transform, With<Player>>,
    panel: Query<Entity, With<MapPanel>>,
    mut commands: Commands,
    mut since: Local<f32>,
) {
    *since += time.delta_secs();
    if *since < 0.2 {
        return;
    }
    *since = 0.0;
    let Ok(panel) = panel.single() else {
        return;
    };
    commands.entity(panel).despawn_related::<Children>();
    if !floor.ready {
        return;
    }
    // Fit the whole floor, so the map doesn't give away its shape by
    // rescaling as you explore.
    let rects: Vec<(PlacementId, Vec2, Vec2)> = layout
        .iter()
        .filter_map(|(id, p)| {
            let def = catalog.get(p.room)?;
            let min = Vec2::new(p.origin.x as f32, p.origin.y as f32);
            Some((
                id,
                min,
                Vec2::new(def.size.width as f32, def.size.height as f32),
            ))
        })
        .collect();
    let lo = rects
        .iter()
        .fold(Vec2::splat(f32::MAX), |a, (_, m, _)| a.min(*m));
    let hi = rects
        .iter()
        .fold(Vec2::splat(f32::MIN), |a, (_, m, s)| a.max(*m + *s));
    let span = (hi - lo).max_element().max(1.0);
    let scale = (MAP_SIZE - 12.0) / span;
    let offset = (Vec2::splat(MAP_SIZE) - (hi - lo) * scale) / 2.0;
    // Tiles (y up) → panel px (y down).
    let to_panel = |min: Vec2, size: Vec2| {
        let x = offset.x + (min.x - lo.x) * scale;
        let y = offset.y + (hi.y - (min.y + size.y)) * scale;
        (x, y, size * scale)
    };
    let mut dot = |min: Vec2, size: Vec2, color: Color| {
        let (x, y, size) = to_panel(min, size);
        commands.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(x),
                top: Val::Px(y),
                width: Val::Px(size.x.max(2.0)),
                height: Val::Px(size.y.max(2.0)),
                ..default()
            },
            BackgroundColor(color),
            ChildOf(panel),
        ));
    };
    for &(id, min, size) in &rects {
        if floor.visited.contains(&id) {
            dot(min, size, Color::srgba(0.75, 0.72, 0.65, 0.85));
        }
    }
    let marker = |id: Option<PlacementId>| {
        let id = id?;
        floor.visited.contains(&id).then_some(())?;
        rects
            .iter()
            .find(|(r, _, _)| *r == id)
            .map(|(_, m, s)| *m + *s / 2.0)
    };
    if let Some(center) = marker(floor.exit_room) {
        dot(center - 1.0, Vec2::splat(2.0), Color::srgb(1.0, 0.8, 0.2));
    }
    if !floor.has_rune
        && let Some(center) = marker(floor.rune_room)
    {
        dot(center - 1.0, Vec2::splat(2.0), Color::srgb(0.4, 1.0, 1.0));
    }
    let grid = catalog.grid_size().max(1) as f32;
    if let Ok(player) = player.single() {
        let tile = player.translation.truncate() / grid;
        dot(tile - 0.75, Vec2::splat(1.5), Color::srgb(1.0, 0.25, 0.25));
    }
}

fn overlay(commands: &mut Commands, title: &str, body: String) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                row_gap: Val::Px(18.0),
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.02, 0.05, 0.72)),
            GlobalZIndex(10),
            Overlay,
        ))
        .with_children(|parent| {
            parent.spawn((Text::new(title), text(64.0)));
            parent.spawn((
                Text::new(body),
                text(20.0),
                TextLayout::justify(Justify::Center),
            ));
        });
}

fn show_title(mut commands: Commands, best: Res<Best>) {
    let best = if best.0 > 0 {
        format!("\n\nBest score: {}", best.0)
    } else {
        String::new()
    };
    overlay(
        &mut commands,
        "TINY DELVE",
        format!(
            "Each floor hides a rune. Find it, then take the ladder down.\n\
             Gold buys rest on the way down; chests in vaults sharpen your sword.\n\
             How deep can you go?\n\n\
             WASD move   |   Arrows / Space swing   |   Shift dash\n\n\
             Press Enter to begin{best}"
        ),
    );
}

fn show_game_over(mut commands: Commands, run: Res<Run>, mut best: ResMut<Best>) {
    let score = run.score();
    let record = if score > best.0 {
        best.0 = score;
        "  New best!"
    } else {
        ""
    };
    overlay(
        &mut commands,
        "YOU DIED",
        format!(
            "Depth {}   |   Gold found {}   |   Monsters slain {}\n\nScore {score}{record}\n\n\
             Press Enter to delve again",
            run.depth, run.looted, run.kills
        ),
    );
}

fn clear_overlay(mut commands: Commands, overlays: Query<Entity, With<Overlay>>) {
    for entity in &overlays {
        commands.entity(entity).despawn();
    }
}

fn overlay_input(
    keys: Res<ButtonInput<KeyCode>>,
    screen: Res<State<Screen>>,
    mut next: ResMut<NextState<Screen>>,
    generation: Res<State<GenerationState>>,
) {
    if *generation.get() != GenerationState::Ready {
        return;
    }
    if *screen.get() != Screen::Playing
        && keys.any_just_pressed([KeyCode::Enter, KeyCode::NumpadEnter])
    {
        next.set(Screen::Playing);
    }
}
