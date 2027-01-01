//! What the user chooses for the first page: how the tile "Programs" shows them (`Tile`), and how the page is laid out
//! (`Page`). Both are kept in data\app.json beside the ring around the orbit; a value nobody knows is the first choice.
use serde_json::Value;

/// How the tile "Programs" shows the programs.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Tile {
    #[default]
    Quiet,
    Floor,
    Blocks,
}
impl Tile {
    /// Each choice: its name in app.json, what it is called, and what it shows.
    pub const ALL: [(Tile, &'static str, &'static str, &'static str); 3] = [
        (Tile::Quiet, "water", "Quiet water", "Bubbles as big as their CPU use, first in the surface, the others deeper, paused at the bottom."),
        (Tile::Floor, "floor", "Sea floor", "First rides the waves, normal floats, lowered swims in the dark below, paused is a stone in the sand."),
        (Tile::Blocks, "blocks", "Blocks", "One field, shared by CPU use. The biggest program is at the top left."),
    ];
    pub const KEY: &'static str = "programsLook";
    fn at(self) -> usize {
        Self::ALL.iter().position(|x| x.0 == self).unwrap_or(0)
    }
    pub fn key(self) -> &'static str {
        Self::ALL[self.at()].1
    }
    pub fn name(self) -> &'static str {
        Self::ALL[self.at()].2
    }
    pub fn says(self) -> &'static str {
        Self::ALL[self.at()].3
    }
    pub fn read(o: Option<&Value>) -> Tile {
        o.and_then(|o| o[Self::KEY].as_str()).and_then(|k| Self::ALL.iter().find(|x| x.1 == k)).map_or(Tile::default(), |x| x.0)
    }
}

/// How the first page is laid out.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Page {
    #[default]
    Tidy,
    Wide,
    Sea,
}
impl Page {
    pub const ALL: [(Page, &'static str, &'static str, &'static str); 3] = [
        (Page::Tidy, "tidy", "Tidy", "The orbit at the left, everything else in one column beside it."),
        (Page::Wide, "wide", "Wide", "A smaller orbit, larger charts, and the programs over the whole width."),
        (Page::Sea, "sea", "Big sea", "The programs take the place of the orbit, its numbers are tiles."),
    ];
    pub const KEY: &'static str = "overviewLayout";
    fn at(self) -> usize {
        Self::ALL.iter().position(|x| x.0 == self).unwrap_or(0)
    }
    pub fn key(self) -> &'static str {
        Self::ALL[self.at()].1
    }
    pub fn name(self) -> &'static str {
        Self::ALL[self.at()].2
    }
    pub fn says(self) -> &'static str {
        Self::ALL[self.at()].3
    }
    pub fn read(o: Option<&Value>) -> Page {
        o.and_then(|o| o[Self::KEY].as_str()).and_then(|k| Self::ALL.iter().find(|x| x.1 == k)).map_or(Page::default(), |x| x.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Each choice comes back as it was kept; nothing kept, or a value of another version, is the first one.
    #[test]
    fn a_choice_is_kept_and_an_unknown_one_is_the_first() {
        for x in Tile::ALL {
            assert_eq!(Tile::read(Some(&serde_json::json!({ Tile::KEY: x.0.key() }))), x.0);
        }
        for x in Page::ALL {
            assert_eq!(Page::read(Some(&serde_json::json!({ Page::KEY: x.0.key() }))), x.0);
        }
        for o in [None, Some(serde_json::json!({})), Some(serde_json::json!({ Tile::KEY: "lava", Page::KEY: "lava" })), Some(serde_json::json!({ Tile::KEY: 3, Page::KEY: null }))] {
            assert_eq!((Tile::read(o.as_ref()), Page::read(o.as_ref())), (Tile::Quiet, Page::Tidy), "{o:?}");
        }
    }
}