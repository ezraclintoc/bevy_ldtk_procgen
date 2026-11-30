//! The acceptance criterion `examples/minimal.rs`'s original header named:
//! the full loop — asset load → catalog → start room → door filling →
//! spawned entities → culling — driven through the **public API only**,
//! in a real `App` with no GPU. `MinimalPlugins` + `AssetPlugin` stand in
//! for `DefaultPlugins`; nothing here renders.
//!
//! Runs against the `_notileset` fixture: bevy 0.18's image load pipeline
//! does not complete without a live renderer (the `.ldtk` itself loads
//! fine), so a headless e2e needs a project with no texture dependencies —
//! same 44 rooms and 97 doors as the real fixture, tileset references
//! stripped. Windowed coverage of the real asset is the examples' job.
//!
//! Asserts are loose lower bounds, never exact counts: the seed is fixed,
//! but the point of this test is "the pipeline works", not "the layout is
//! exactly this" — tighter reproducibility claims live in the `generator/`
//! unit tests where they can be exact.

use bevy::app::SubApp;
use bevy::asset::AssetPlugin;
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::state::app::StatesPlugin;
use bevy_ecs_ldtk::prelude::*;

use bevy_ldtk_procgen::prelude::*;

/// `bevy_ecs_ldtk` pulls in `bevy_ecs_tilemap` with its `render` feature,
/// whose plugin does `app.sub_app_mut(RenderApp)` at build time — a hard
/// requirement for a render sub-app even when nothing will ever be
/// extracted. A bare `SubApp` satisfies it: with no `update_schedule` it
/// never runs anything, so tilemap's render systems stay dormant; only
/// their *registration* had to succeed.
fn stub_render_app(app: &mut App) {
    let render_app = SubApp::new();
    app.insert_sub_app(RenderApp, render_app);
}

/// What the consumer side of the API observes, collected by the system at
/// the bottom of this file.
#[derive(Resource, Default)]
struct Observed {
    placed: Vec<RoomId>,
    spawned: Vec<RoomId>,
    despawned: Vec<RoomId>,
    abandoned: usize,
    failed: usize,
    settled: usize,
}

fn record_events(
    mut placed: MessageReader<RoomPlaced>,
    mut spawned: MessageReader<RoomSpawned>,
    mut despawned: MessageReader<RoomDespawned>,
    mut abandoned: MessageReader<DoorAbandoned>,
    mut failed: MessageReader<GenerationFailed>,
    mut settled: MessageReader<GenerationSettled>,
    mut observed: ResMut<Observed>,
) {
    for event in placed.read() {
        observed.placed.push(event.room);
    }
    for event in spawned.read() {
        observed.spawned.push(event.room);
    }
    for event in despawned.read() {
        observed.despawned.push(event.room);
    }
    observed.abandoned += abandoned.read().count();
    observed.failed += failed.read().count();
    observed.settled += settled.read().count();
}

/// Moves the anchor so the cull side of the hysteresis band has something
/// to do, without leaving every room behind.
///
/// Writes `GlobalTransform` (what the generator reads) as well as
/// `Transform`: the headless app has no `TransformPlugin` to propagate it.
fn move_anchor(
    mut anchors: Query<(&mut Transform, &mut GlobalTransform), With<GenerationAnchor>>,
    layout: Res<LayoutRes>,
    catalog: Res<CatalogRes>,
    mut moved: Local<bool>,
) {
    if *moved || layout.placed_count() < 5 {
        return;
    }
    let grid_size = catalog.grid_size() as f32;
    // Half a room-width east — enough to push the earliest rooms toward the
    // despawn threshold while generation continues ahead.
    let east = (catalog.spatial_cell_size() as f32 * grid_size) / 2.0;
    for (mut transform, mut global) in anchors.iter_mut() {
        transform.translation.x += east;
        *global = GlobalTransform::from(*transform);
    }
    *moved = true;
}

/// The headless app every test here drives, with `plugin` as the generator.
fn headless_app(plugin: GeneratorPlugin) -> App {
    let mut app = App::new();

    // Headless stand-in for DefaultPlugins: task pools (asset I/O), assets,
    // state machinery, and the asset types `bevy_ecs_ldtk`'s spawn path
    // touches. No render plugins — nothing in this test needs a GPU.
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin::default(),
        ImagePlugin::default_nearest(),
        StatesPlugin::default(),
    ));
    stub_render_app(&mut app);
    // `ImagePlugin` inits `Image` but not the atlas layout type that
    // `bevy_ecs_ldtk`'s level spawn path writes to.
    app.init_asset::<TextureAtlasLayout>();
    // bevy_ecs_tilemap 0.20 loads its shader at plugin build, and with no
    // render plugins nothing else registers the asset type.
    app.init_asset::<bevy::shader::Shader>();
    app.insert_resource(ClearColor::default())
        .add_plugins(LdtkPlugin)
        .add_plugins(plugin);
    // The anchor is the camera in the real examples; here just a transform
    // at the origin. GlobalTransform arrives via required components.
    app.world_mut()
        .spawn((Transform::default(), GenerationAnchor));
    app
}

const MAP: &str = "tiny-dungeon/ezraclintoc_kenney-tiny-dungeon_16px_notileset.ldtk";

/// Updates `app` until its first room is placed, then `extra` more frames.
///
/// Loading the project takes wall-clock time on the asset task pool, not a
/// number of frames, so a fixed frame count is a flake on a busy machine: it
/// can run out before the catalog exists.
fn run_until_placed(app: &mut App, extra: u32) {
    let mut after = 0;
    for _ in 0..20_000 {
        app.update();
        if app.world().resource::<LayoutRes>().placed_count() > 0 {
            after += 1;
            if after >= extra {
                return;
            }
        }
    }
    panic!("nothing was placed in 20000 frames");
}

#[test]
fn streaming_generation_runs_end_to_end() {
    let mut app = headless_app(GeneratorPlugin::new(MAP, 800.0).with_seed(1234));
    app.init_resource::<Observed>()
        .add_systems(Update, (record_events, move_anchor));

    // Streaming fills and spawns are throttled per frame by design; give
    // them plenty once loading is done.
    run_until_placed(&mut app, 300);

    // All mutable world access ends here — every `Res` borrow below is
    // taken afterward, so they can't overlap.
    let anchor_px = {
        // Filtered, not plain `query::<&GlobalTransform>`: spawned room
        // entities carry transforms too.
        let mut q = app
            .world_mut()
            .query_filtered::<&GlobalTransform, With<GenerationAnchor>>();
        q.single(app.world())
            .expect("test spawned exactly one anchor")
            .translation()
            .truncate()
    };

    let observed = app.world().resource::<Observed>();
    let state = app.world().resource::<State<GenerationState>>();
    assert_eq!(
        state.get(),
        &GenerationState::Ready,
        "generation must reach Ready and stay there"
    );
    assert_eq!(
        observed.failed, 0,
        "nothing should fail on the bundled catalog"
    );
    assert_eq!(
        observed.abandoned, 0,
        "no door should be abandoned on the bundled catalog — abandoned doors are \
         the dead-door path firing (DESIGN.md §9), i.e. doors the validity checks \
         could never fill"
    );

    let layout = app.world().resource::<LayoutRes>();
    assert!(
        layout.placed_count() >= 5,
        "the dungeon must grow well past the start room, got {}",
        layout.placed_count()
    );
    assert_eq!(
        observed.placed.len(),
        layout.placed_count(),
        "every placement must have raised RoomPlaced exactly once"
    );
    assert!(
        !observed.spawned.is_empty(),
        "placed rooms must become spawned entities"
    );
    assert!(
        observed.settled >= 1,
        "with the anchor still, generation must fill its ring and report \
         GenerationSettled"
    );

    // Point → room: the anchor sits inside the start room it spawned in
    // (start rooms are placed centered on their anchor).
    let catalog = app.world().resource::<CatalogRes>();
    let grid_size = catalog.grid_size() as f32;
    let tile = TilePos {
        x: (anchor_px.x / grid_size).floor() as i32,
        y: (anchor_px.y / grid_size).floor() as i32,
    };
    let here = layout.room_at(catalog, tile);
    assert!(
        here.is_some(),
        "the anchor's own tile must resolve to a room via the point query"
    );

    // The start room was placed centered on the anchor's ORIGINAL position
    // (the origin); the moved anchor has since wandered east, possibly into
    // a neighbour, and generation followed it. Both tiles resolve.
    assert!(
        layout.room_at(catalog, TilePos { x: 0, y: 0 }).is_some(),
        "the start tile must still resolve to the start room"
    );

    // Layout invariants over the whole streamed dungeon (same assertions as
    // generator/place.rs's streamed test, but against everything the real
    // plugin produced across 300 frames):
    //   1. footprints pairwise disjoint — no room was ever placed on
    //      another;
    //   2. every open door's reservation is free of rooms and of every
    //      other open door's reservation — no placement sealed a door shut,
    //      no two open doors compete for the same space, and no room was
    //      born with a door opening into another room's interior.
    let placements: Vec<(RoomId, TilePos)> =
        layout.iter().map(|(_, p)| (p.room, p.origin)).collect();
    for (i, &(room_a, origin_a)) in placements.iter().enumerate() {
        let def_a = catalog.get(room_a).expect("placed room must exist");
        let rect_a = TileRect {
            min: origin_a,
            size: def_a.size,
        };
        for &(room_b, origin_b) in placements.iter().skip(i + 1) {
            let def_b = catalog.get(room_b).expect("placed room must exist");
            let rect_b = TileRect {
                min: origin_b,
                size: def_b.size,
            };
            assert!(
                !overlaps(rect_a, rect_b),
                "rooms must never overlap: {rect_a:?} vs {rect_b:?}"
            );
        }
    }

    let mut reserved: Vec<TileRect> = Vec::new();
    for (_, open) in layout.open_doors().collect::<Vec<_>>() {
        let pos = open_door_pos(layout, catalog, *open).expect("open door of a live placement");
        let placement = layout.get(open.placement).expect("live placement");
        let def = catalog.get(placement.room).expect("live room");
        let door = def.doors.get(open.door as usize).expect("live door");
        let Some(area) = catalog.door_reservation(pos, door.dir, door.width) else {
            continue;
        };
        for (_, other) in layout.iter() {
            let other_def = catalog.get(other.room).expect("placed room");
            assert!(
                !overlaps(
                    area,
                    TileRect {
                        min: other.origin,
                        size: other_def.size,
                    },
                ),
                "open door's reservation at {pos:?} is occupied — the door was sealed"
            );
        }
        for &earlier in &reserved {
            assert!(
                !overlaps(area, earlier),
                "open door's reservation at {pos:?} overlaps another open door's"
            );
        }
        reserved.push(area);
    }
    let open_doors = reserved.len();
    assert!(
        open_doors > 0,
        "a streaming dungeon must still have open doors ahead of the anchor"
    );
}

/// Room area (tiles) of the room roots spawned each frame.
#[derive(Resource, Default)]
struct SpawnedPerFrame(Vec<Vec<u32>>);

fn record_spawn_area(
    added: Query<&Name, Added<LevelSet>>,
    catalog: Res<CatalogRes>,
    mut frames: ResMut<SpawnedPerFrame>,
) {
    let areas = added
        .iter()
        .filter_map(|name| catalog.iter().find(|d| d.identifier == name.as_str()))
        .map(|d| d.size.width * d.size.height)
        .collect();
    frames.0.push(areas);
}

#[test]
fn fixed_spawn_budget_caps_tiles_per_frame() {
    const BUDGET: u32 = 100;
    let mut app = headless_app(
        GeneratorPlugin::new(MAP, 800.0)
            .with_seed(1234)
            .with_spawn_budget(SpawnBudget::Fixed(BUDGET)),
    );
    app.init_resource::<SpawnedPerFrame>()
        .add_systems(Last, record_spawn_area);
    run_until_placed(&mut app, 300);
    let frames = &app.world().resource::<SpawnedPerFrame>().0;
    let total: usize = frames.iter().map(Vec::len).sum();
    assert!(total > 20, "rooms must keep spawning, got {total}");
    for areas in frames {
        let sum: u32 = areas.iter().sum();
        assert!(
            sum <= BUDGET || areas.len() == 1,
            "frame spawned {areas:?} = {sum} tiles over a {BUDGET}-tile budget"
        );
    }
    assert_eq!(app.world().resource::<SpawnRate>().tiles_per_frame, BUDGET);
}

/// `with_max_rooms(max, CountBy::All)` is a ceiling on the whole Layout,
/// start room included. The start room is placed outside the door loop, so
/// it must still be counted toward the ceiling; a fresh dungeon whose first
/// frame placed `max` rooms *after* the start room overshot by one.
#[test]
fn max_rooms_ceiling_counts_the_start_room() {
    for max in [3, 8, 20] {
        // A generation ring far wider than the dungeon can grow, so the
        // ceiling, not the radius, is what stops it.
        let mut app = headless_app(
            GeneratorPlugin::new(MAP, 4000.0)
                .with_seed(1234)
                .with_max_rooms(max, CountBy::All),
        );
        // The whole bounded dungeon is placed within a few frames of the
        // start room: the ring covers it and the budget is 64 rooms a frame.
        run_until_placed(&mut app, 30);
        let placed = app.world().resource::<LayoutRes>().placed_count();
        // Exact, not `<=`: on this map and seed the ceiling binds, so an
        // undershoot (say, the start room counted twice) is a bug too.
        assert_eq!(placed, max, "with_max_rooms({max}) placed {placed} rooms");
    }
}

/// `MaxRooms` is live: raising it grows a dungeon that had settled at the
/// old ceiling, and the new total is exact.
#[test]
fn raising_the_room_ceiling_grows_a_settled_dungeon() {
    let mut app = headless_app(
        GeneratorPlugin::new(MAP, 4000.0)
            .with_seed(1234)
            .with_max_rooms(4, CountBy::All),
    );
    run_until_placed(&mut app, 30);
    assert_eq!(app.world().resource::<LayoutRes>().placed_count(), 4);

    app.world_mut().resource_mut::<MaxRooms>().0 = Some((12, CountBy::All));
    for _ in 0..30 {
        app.update();
    }
    assert_eq!(app.world().resource::<LayoutRes>().placed_count(), 12);

    // Lowering it never removes anything: the Layout only grows.
    app.world_mut().resource_mut::<MaxRooms>().0 = Some((2, CountBy::All));
    for _ in 0..10 {
        app.update();
    }
    assert_eq!(app.world().resource::<LayoutRes>().placed_count(), 12);
}

/// `GenerationStart` is read when a dungeon begins, so changing it and then
/// regenerating starts the new dungeon from the named room.
#[test]
fn generation_start_applies_on_regenerate() {
    let mut app = headless_app(
        GeneratorPlugin::new(MAP, 800.0)
            .with_seed(1234)
            .with_start(StartRoom::Named("Room_Spawn_1".into())),
    );
    run_until_placed(&mut app, 5);
    let first_room = |app: &App| {
        let layout = app.world().resource::<LayoutRes>();
        let catalog = app.world().resource::<CatalogRes>();
        let (_, first) = layout.iter().next().expect("a start room");
        catalog
            .get(first.room)
            .expect("a catalog room")
            .identifier
            .clone()
    };
    assert_eq!(first_room(&app), "Room_Spawn_1");

    app.world_mut().resource_mut::<GenerationStart>().0 = StartRoom::Named("Room_Spawn_3".into());
    app.world_mut().write_message(Regenerate { seed: Some(7) });
    for _ in 0..10 {
        app.update();
    }
    assert_eq!(first_room(&app), "Room_Spawn_3");
}

/// `placement_at` finds the instance under a tile, consistently with
/// `room_at`, and `RoomId::index` is catalog order.
#[test]
fn placement_at_and_room_index_agree_with_the_layout() {
    let mut app = headless_app(GeneratorPlugin::new(MAP, 800.0).with_seed(99));
    run_until_placed(&mut app, 20);
    let layout = app.world().resource::<LayoutRes>();
    let catalog = app.world().resource::<CatalogRes>();
    assert!(layout.placed_count() > 3);
    for (id, placement) in layout.iter() {
        let def = catalog.get(placement.room).expect("placed room");
        let corner = placement.origin;
        let (found, at) = layout
            .placement_at(catalog, corner)
            .expect("its own corner");
        assert_eq!(found, id);
        assert_eq!(at.origin, placement.origin);
        assert_eq!(layout.room_at(catalog, corner), Some(placement.room));
        assert_eq!(
            catalog.iter().nth(placement.room.index()).map(|d| &d.iid),
            Some(&def.iid)
        );
        assert_eq!(layout.iter().nth(id.index()).map(|(i, _)| i), Some(id));
        // Half-open: the far corner's last tile is inside, the next is not
        // (unless a neighbour starts there, which must then be another id).
        let last = TilePos {
            x: corner.x + def.size.width as i32 - 1,
            y: corner.y + def.size.height as i32 - 1,
        };
        assert_eq!(layout.placement_at(catalog, last).map(|(i, _)| i), Some(id));
        let past = TilePos {
            x: corner.x + def.size.width as i32,
            y: corner.y,
        };
        assert_ne!(layout.placement_at(catalog, past).map(|(i, _)| i), Some(id));
    }
    let nowhere = TilePos {
        x: 1_000_000,
        y: 1_000_000,
    };
    assert!(layout.placement_at(catalog, nowhere).is_none());
}

/// A start room that matches nothing fails generation; fixing it and
/// sending `Regenerate` recovers without restarting the app.
#[test]
fn a_bad_generation_start_recovers_on_regenerate() {
    let mut app = headless_app(GeneratorPlugin::new(MAP, 800.0).with_seed(3));
    run_until_placed(&mut app, 2);
    let state = |app: &App| *app.world().resource::<State<GenerationState>>().get();

    app.world_mut().resource_mut::<GenerationStart>().0 = StartRoom::Named("No such room".into());
    app.world_mut().write_message(Regenerate { seed: None });
    for _ in 0..5 {
        app.update();
    }
    assert_eq!(state(&app), GenerationState::Failed);
    assert_eq!(app.world().resource::<LayoutRes>().placed_count(), 0);

    app.world_mut().resource_mut::<GenerationStart>().0 = StartRoom::Any;
    app.world_mut().write_message(Regenerate { seed: None });
    for _ in 0..10 {
        app.update();
    }
    assert_eq!(state(&app), GenerationState::Ready);
    assert!(app.world().resource::<LayoutRes>().placed_count() > 0);
}

/// Switching what the ceiling counts recounts progress from the Layout:
/// `CountBy::Tag` for a tag nothing carries has made no progress, so the
/// dungeon keeps growing past the old `All` ceiling.
#[test]
fn changing_count_by_recounts_progress() {
    let mut app = headless_app(
        GeneratorPlugin::new(MAP, 800.0)
            .with_seed(11)
            .with_max_rooms(3, CountBy::All),
    );
    run_until_placed(&mut app, 30);
    assert_eq!(app.world().resource::<LayoutRes>().placed_count(), 3);
    app.world_mut().resource_mut::<MaxRooms>().0 = Some((3, CountBy::Tag("untagged".into())));
    for _ in 0..30 {
        app.update();
    }
    assert!(app.world().resource::<LayoutRes>().placed_count() > 3);
}
