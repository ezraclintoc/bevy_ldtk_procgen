//! The Kenney Tiny Dungeon sheet (CC0) as a texture atlas, and which cell is
//! which sprite.
//!
//! The sheet's cell size is a property of this image, not of the map: sprites
//! are always *drawn* at the map's grid size (`Catalog::grid_size`), so the
//! game keeps working on a project with a different tile size.

use bevy::prelude::*;

const SHEET: &str = "tiny-dungeon/kenney_tiny-dungeon_16px.png";
/// Pixel size of one cell of [`SHEET`] — the image's, not the map's.
const SHEET_CELL: u32 = 16;
const SHEET_COLUMNS: u32 = 12;
const SHEET_ROWS: u32 = 11;

/// Sheet cells, numbered row-major from the top left.
pub(crate) mod cell {
    pub(crate) const KNIGHT: usize = 97;
    pub(crate) const SLIME: usize = 108;
    pub(crate) const CYCLOPS: usize = 109;
    pub(crate) const WIZARD: usize = 111;
    pub(crate) const BAT: usize = 120;
    pub(crate) const GHOST: usize = 121;
    pub(crate) const SPIDER: usize = 122;
    pub(crate) const SWORD: usize = 104;
    pub(crate) const COIN: usize = 102;
    pub(crate) const HEART: usize = 115;
    pub(crate) const BIG_HEART: usize = 116;
    pub(crate) const CHEST: usize = 89;
    pub(crate) const CHEST_OPEN: usize = 90;
    pub(crate) const RUNE: usize = 56;
    pub(crate) const LADDER: usize = 68;
    pub(crate) const BRICKS: usize = 40;
    pub(crate) const BOLT: usize = 128;
}

#[derive(Resource)]
pub(crate) struct Sheet {
    image: Handle<Image>,
    layout: Handle<TextureAtlasLayout>,
}

impl Sheet {
    fn atlas(&self, index: usize) -> TextureAtlas {
        TextureAtlas {
            layout: self.layout.clone(),
            index,
        }
    }

    /// A world sprite of sheet cell `index`, drawn `size` px square.
    pub(crate) fn sprite(&self, index: usize, size: f32) -> Sprite {
        let mut sprite = Sprite::from_atlas_image(self.image.clone(), self.atlas(index));
        sprite.custom_size = Some(Vec2::splat(size));
        sprite
    }

    /// A UI image of sheet cell `index`.
    pub(crate) fn icon(&self, index: usize) -> ImageNode {
        ImageNode::from_atlas_image(self.image.clone(), self.atlas(index))
    }
}

pub(crate) fn plugin(app: &mut App) {
    app.add_systems(PreStartup, load);
}

fn load(
    mut commands: Commands,
    assets: Res<AssetServer>,
    mut layouts: ResMut<Assets<TextureAtlasLayout>>,
) {
    let layout = TextureAtlasLayout::from_grid(
        UVec2::splat(SHEET_CELL),
        SHEET_COLUMNS,
        SHEET_ROWS,
        None,
        None,
    );
    commands.insert_resource(Sheet {
        image: assets.load(SHEET),
        layout: layouts.add(layout),
    });
}
