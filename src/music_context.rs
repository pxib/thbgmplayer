pub const EXTRA: u8 = 7;
pub const PHANTASM: u8 = 8;

pub fn stage_label(stage: u8) -> &'static str {
    [
        "", "Stage 1", "Stage 2", "Stage 3", "Stage 4", "Stage 5", "Stage 6", "Extra", "Phantasm",
    ][usize::from(stage)]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Stage(u8),
    Boss(u8),
    FirstTwoBosses,
    FinalSpell,
}

impl Role {
    pub fn label(self) -> String {
        match self {
            Self::Stage(stage) => format!("{} theme", stage_label(stage)),
            Self::Boss(stage) => format!("{} boss", stage_label(stage)),
            Self::FirstTwoBosses => "Stage 1 and 2 boss".to_owned(),
            Self::FinalSpell => "Final spell theme".to_owned(),
        }
    }
}

// Stage/BGM assignments follow the games' Music Rooms and stage title cards.
// https://www.thpatch.net/wiki/Touhou_Patch_Center:List_of_music_themes/en
// https://www.thpatch.net/wiki/Th08/Images/en
pub fn role(game: &str, track: &str) -> Option<Role> {
    use Role::{Boss, FinalSpell, Stage};

    // These two PC-98 games use score names instead of numbered WAV stems.
    if matches!(game, "th04" | "th05") {
        let stem = track
            .strip_prefix("g_st")
            .or_else(|| track.strip_prefix("st"))?;
        let number: u8 = stem.get(..2)?.parse().ok()?;
        let stage = number + 1;
        return match stem.get(2..)? {
            "" if number <= 6 => Some(Stage(stage)),
            "" if (game, number) == ("th04", 10) => Some(Stage(1)),
            "b" if number <= 6 => Some(Boss(stage)),
            "c" if matches!((game, number), ("th04", 3 | 6) | ("th05", 3)) => Some(Boss(stage)),
            "d" if (game, number) == ("th05", 3) => Some(Boss(stage)),
            _ => None,
        };
    }

    let (prefix, number) = track.split_once('_')?;
    if game != prefix && (game, prefix) != ("th128", "th12.8") {
        return None;
    }
    let number: u8 = number.parse().ok()?;
    match (game, number) {
        ("th07", 14) => Some(Boss(6)),
        ("th07", 15) => Some(Stage(EXTRA)),
        ("th07", 16) => Some(Boss(EXTRA)),
        ("th07", 17) => Some(Stage(PHANTASM)),
        ("th07", 18) => Some(Boss(PHANTASM)),
        ("th08", 9 | 10) => Some(Boss(4)),
        ("th08", 11) => Some(Stage(5)),
        ("th08", 12) => Some(Boss(5)),
        ("th08", 13) => Some(Stage(6)),
        ("th08", 14 | 15) => Some(Boss(6)),
        ("th08", 16) => Some(FinalSpell),
        ("th08", 17) => Some(Stage(EXTRA)),
        ("th08", 18) => Some(Boss(EXTRA)),
        ("th128", 2 | 4 | 5) => Some(Stage(if number == 2 { 1 } else { number - 2 })),
        ("th128", 3) => Some(Role::FirstTwoBosses),
        ("th128", 6) => Some(Boss(3)),
        ("th128", 7) => Some(Stage(EXTRA)),
        ("th128", 8) if prefix == "th12.8" => Some(Boss(EXTRA)),
        (
            "th06" | "th10" | "th11" | "th12" | "th13" | "th14" | "th15" | "th16" | "th17" | "th18"
            | "th20",
            2..=15,
        )
        | ("th07", 2..=13)
        | ("th08", 2..=8) => {
            let stage = number / 2;
            Some(if number % 2 == 0 {
                Stage(stage)
            } else {
                Boss(stage)
            })
        }
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImperishableRoute {
    pub powerful: bool,
    pub final_b: bool,
}

impl ImperishableRoute {
    pub fn numbers(self) -> [u8; 15] {
        [
            2,
            3,
            4,
            5,
            6,
            7,
            8,
            if self.powerful { 10 } else { 9 },
            11,
            12,
            13,
            if self.final_b { 15 } else { 14 },
            16,
            19,
            20,
        ]
    }
}
