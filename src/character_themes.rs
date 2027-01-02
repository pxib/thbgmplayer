use crate::player::PlaylistEntry;

pub fn subtitle(entry: &PlaylistEntry) -> Option<String> {
    for_entry(entry).map(|character| format!("{character}’s theme"))
}

pub fn for_entry(entry: &PlaylistEntry) -> Option<&'static str> {
    let (game, track) = entry.music_room_key()?;
    for_track(&game, &track, entry.name())
}

pub fn members(credit: &'static str) -> impl Iterator<Item = &'static str> {
    match credit {
        "Lunasa, Merlin & Lyrica Prismriver" => {
            "Lunasa Prismriver & Merlin Prismriver & Lyrica Prismriver"
        }
        "Mai & Satono" => "Mai Teireida & Satono Nishida",
        "Benben & Yatsuhashi Tsukumo" => "Benben Tsukumo & Yatsuhashi Tsukumo",
        _ => credit,
    }
    .split(" & ")
}

pub fn for_track(game: &str, track: &str, title: &str) -> Option<&'static str> {
    if let Some(character) = versus_title_theme(game, title) {
        return character;
    }
    Some(match (game, track) {
        // https://thbwiki.cc/东方灵异传/Music
        ("th01", "st0") | ("th05", "r_01") => "Reimu Hakurei",

        // PC-98 score filenames follow the Music Room entries handled in pc98.rs.
        // Character assignments follow the games' Music Room track lists.
        // https://www.thpatch.net/wiki/Touhou_Patch_Center:List_of_music_themes/en
        ("th02", "boss1" | "boss5") | ("th05", "h_st00b" | "h_st05b") => "Rika",
        ("th02", "boss4") | ("th05", "h_st01b") => "Meira",
        ("th02", "boss3") | ("th05", "h_st03b") => "Marisa Kirisame",
        ("th02", "mima") | ("th05", "h_st04b") => "Mima",

        ("th03", "00mm" | "y_00mm") | ("th05", "y_00mm") => "Reimu Hakurei",
        ("th03", "01mm" | "y_01mm") | ("th05", "y_01mm") => "Mima",
        ("th03", "02mm" | "y_02mm") | ("th05", "y_02mm") => "Marisa Kirisame",
        ("th03", "03mm" | "y_03mm") | ("th05", "y_03mm") => "Ellen",
        ("th03", "04mm" | "y_04mm") | ("th05", "y_04mm") => "Kotohime",
        ("th03", "05mm" | "y_05mm") | ("th05", "y_05mm") => "Kana Anaberal",
        ("th03", "06mm" | "y_06mm") | ("th05", "y_06mm") => "Rikako Asakura",
        ("th03", "07mm" | "y_07mm") | ("th05", "y_07mm") => "Chiyuri Kitashirakawa",
        ("th03", "08mm" | "y_08mm") | ("th05", "y_08mm") => "Yumemi Okazaki",

        ("th04", "st00b" | "g_st00b") | ("th05", "g_st00b") => "Orange",
        ("th04", "st01b" | "g_st01b") | ("th05", "g_st01b") => "Kurumi",
        ("th04", "st02b" | "g_st02b") | ("th05", "g_st02b") => "Elly",
        ("th04", "st03c" | "g_st03c") | ("th05", "g_st03c") => "Reimu Hakurei",
        ("th04", "st03b" | "g_st03b") | ("th05", "g_st03b") => "Marisa Kirisame",
        ("th04", "st04b" | "g_st04b" | "st05b" | "g_st05b")
        | ("th05", "g_st04b" | "g_st05b") => "Yuuka Kazami",
        ("th04", "st06b" | "g_st06b") | ("th05", "g_st06b") => "Mugetsu",
        ("th04", "st06c" | "g_st06c") | ("th05", "g_st06c") => "Gengetsu",

        ("th05", "st00b") => "Sara",
        ("th05", "st01b") => "Louise",
        ("th05", "st02b") => "Alice Margatroid",
        ("th05", "st03b") => "Yuki & Mai",
        ("th05", "st03c") => "Yuki",
        ("th05", "st03d") => "Mai",
        ("th05", "st04b") => "Yumeko",
        ("th05", "st05b") => "Shinki",
        ("th05", "st06b") => "Alice Margatroid",

        // https://www.thpatch.net/wiki/Th06/Music/en
        ("th06", "th06_03") => "Rumia",
        ("th06", "th06_05") => "Cirno",
        ("th06", "th06_07") => "Hong Meiling",
        ("th06", "th06_09") => "Patchouli Knowledge",
        ("th06", "th06_11") => "Sakuya Izayoi",
        ("th06", "th06_13") => "Remilia Scarlet",
        ("th06", "th06_15") => "Flandre Scarlet",

        // https://thbwiki.cc/东方妖妖梦/Music
        ("th07", "th07_03") => "Letty Whiterock",
        ("th07", "th07_05") => "Chen",
        ("th07", "th07_07") => "Alice Margatroid",
        ("th07", "th07_09") => "Lunasa, Merlin & Lyrica Prismriver",
        ("th07", "th07_11") => "Youmu Konpaku",
        ("th07", "th07_13" | "th07_14") => "Yuyuko Saigyouji",
        ("th07", "th07_16") => "Ran Yakumo",
        ("th07", "th07_18") => "Yukari Yakumo",

        // https://www.thpatch.net/wiki/Th08/Music/en
        ("th08", "th08_03") => "Wriggle Nightbug",
        ("th08", "th08_05") => "Mystia Lorelei",
        ("th08", "th08_07") => "Keine Kamishirasawa",
        ("th08", "th08_09") => "Reimu Hakurei",
        ("th08", "th08_10") => "Marisa Kirisame",
        ("th08", "th08_12") => "Reisen Udongein Inaba",
        ("th08", "th08_14") => "Eirin Yagokoro",
        ("th08", "th08_15") => "Kaguya Houraisan",
        ("th08", "th08_18") => "Fujiwara no Mokou",

        // https://www.thpatch.net/wiki/Th09/Music/en
        ("th09", "th09_02") => "Reimu Hakurei",
        ("th09", "th09_03") => "Marisa Kirisame",
        ("th09", "th09_04") => "Sakuya Izayoi",
        ("th09", "th09_05") => "Youmu Konpaku",
        ("th09", "th09_06") => "Reisen Udongein Inaba",
        ("th09", "th09_07") => "Cirno",
        ("th09", "th09_08") => "Lunasa, Merlin & Lyrica Prismriver",
        ("th09", "th09_09") => "Mystia Lorelei",
        ("th09", "th09_10") => "Tewi Inaba",
        ("th09", "th09_11") => "Aya Shameimaru",
        ("th09", "th09_12") => "Medicine Melancholy",
        ("th09", "th09_13") => "Yuuka Kazami",
        ("th09", "th09_14") => "Komachi Onozuka",
        ("th09", "th09_15") => "Eiki Shiki, Yamaxanadu",

        // https://www.thpatch.net/wiki/Th10/Music/en
        ("th10", "th10_03") => "Minoriko Aki",
        ("th10", "th10_05") => "Hina Kagiyama",
        ("th10", "th10_07") => "Nitori Kawashiro",
        ("th10", "th10_09") => "Aya Shameimaru",
        ("th10", "th10_11") => "Sanae Kochiya",
        ("th10", "th10_13") => "Kanako Yasaka",
        ("th10", "th10_15") => "Suwako Moriya",

        // https://www.thpatch.net/wiki/Th11/Music/en
        ("th11", "th11_03") => "Yamame Kurodani",
        ("th11", "th11_05") => "Parsee Mizuhashi",
        ("th11", "th11_07") => "Yuugi Hoshiguma",
        ("th11", "th11_09") => "Satori Komeiji",
        ("th11", "th11_11") => "Rin Kaenbyou",
        ("th11", "th11_13") => "Utsuho Reiuji",
        ("th11", "th11_15") => "Koishi Komeiji",

        // https://www.thpatch.net/wiki/Th12/Music/en
        ("th12", "th12_03") => "Nazrin",
        ("th12", "th12_05") => "Kogasa Tatara",
        ("th12", "th12_07") => "Ichirin Kumoi & Unzan",
        ("th12", "th12_09") => "Minamitsu Murasa",
        ("th12", "th12_11") => "Shou Toramaru",
        ("th12", "th12_13") => "Byakuren Hijiri",
        ("th12", "th12_15") => "Nue Houjuu",
        ("th128", "th12.8_08") => "Marisa Kirisame",

        // https://www.thpatch.net/wiki/Th13/Music/en
        ("th13", "th13_03") => "Yuyuko Saigyouji",
        ("th13", "th13_05") => "Kyouko Kasodani",
        ("th13", "th13_07") => "Yoshika Miyako",
        ("th13", "th13_09") => "Seiga Kaku",
        ("th13", "th13_11") => "Mononobe no Futo",
        ("th13", "th13_13") => "Toyosatomimi no Miko",
        ("th13", "th13_15") => "Mamizou Futatsuiwa",

        // https://www.thpatch.net/wiki/Th14/Music/en
        ("th14", "th14_03") => "Wakasagihime",
        ("th14", "th14_05") => "Sekibanki",
        ("th14", "th14_07") => "Kagerou Imaizumi",
        ("th14", "th14_09") => "Benben & Yatsuhashi Tsukumo",
        ("th14", "th14_11") => "Seija Kijin",
        ("th14", "th14_13") => "Shinmyoumaru Sukuna",
        ("th14", "th14_15") => "Raiko Horikawa",

        // https://www.thpatch.net/wiki/Th15/Music/en
        ("th15", "th15_03") => "Seiran",
        ("th15", "th15_05") => "Ringo",
        ("th15", "th15_07") => "Doremy Sweet",
        ("th15", "th15_09") => "Sagume Kishin",
        ("th15", "th15_11") => "Clownpiece",
        ("th15", "th15_13") => "Junko",
        ("th15", "th15_15") => "Hecatia Lapislazuli",

        // https://www.thpatch.net/wiki/Th16/Music/ja
        ("th16", "th16_03") => "Eternity Larva",
        ("th16", "th16_05") => "Nemuno Sakata",
        ("th16", "th16_07") => "Aunn Komano",
        ("th16", "th16_09") => "Narumi Yatadera",
        ("th16", "th16_11") => "Mai & Satono",
        ("th16", "th16_13" | "th16_15") => "Okina Matara",

        // https://www.thpatch.net/wiki/Th17/Music/en
        ("th17", "th17_03") => "Eika Ebisu",
        ("th17", "th17_05") => "Urumi Ushizaki",
        ("th17", "th17_07") => "Kutaka Niwatari",
        ("th17", "th17_09") => "Yachie Kicchou",
        ("th17", "th17_11") => "Mayumi Joutouguu",
        ("th17", "th17_13") => "Keiki Haniyasushin",
        ("th17", "th17_15") => "Saki Kurokoma",

        // https://www.thpatch.net/wiki/Th145/Images/en
        ("th145", "reimu1" | "reimu1b") => "Reimu Hakurei",
        ("th145", "marisa1" | "marisa1b") => "Marisa Kirisame",
        ("th145", "ichirin1" | "ichirin1b") => "Ichirin Kumoi & Unzan",
        ("th145", "hijiri1" | "hijiri1b") => "Byakuren Hijiri",
        ("th145", "futo1" | "futo1b") => "Mononobe no Futo",
        ("th145", "miko1" | "miko1b") => "Toyosatomimi no Miko",
        ("th145", "nitori1" | "nitori1b") => "Nitori Kawashiro",
        ("th145", "koishi1" | "koishi1b") => "Koishi Komeiji",
        ("th145", "mamizou1" | "mamizou1b") => "Mamizou Futatsuiwa",
        ("th145", "kokoro1" | "kokoro1b") => "Hata no Kokoro",
        ("th145", "kasen1" | "kasen1b" | "kasen2") => "Kasen Ibaraki",
        ("th145", "mokou1" | "mokou1b") => "Fujiwara no Mokou",
        ("th145", "sinmyoumaru1" | "sinmyoumaru1b") => "Shinmyoumaru Sukuna",
        ("th145", "usami1" | "usami1b") => "Sumireko Usami",
        ("th145", "reisen1" | "reisen1b") => "Reisen Udongein Inaba",

        // https://www.thpatch.net/wiki/Th18/Music/en
        ("th18", "th18_03") => "Mike Goutokuji",
        ("th18", "th18_05") => "Takane Yamashiro",
        ("th18", "th18_07") => "Sannyo Komakusa",
        ("th18", "th18_09") => "Misumaru Tamatsukuri",
        ("th18", "th18_11") => "Megumu Iizunamaru",
        ("th18", "th18_13") => "Chimata Tenkyuu",
        ("th18", "th18_15") => "Momoyo Himemushi",

        // https://www.thpatch.net/wiki/Th19/Music/en
        ("th19", "th19_02") => "Reimu Hakurei",
        ("th19", "th19_03") => "Marisa Kirisame",
        ("th19", "th19_04") => "Suika Ibuki",
        ("th19", "th19_05") => "Son Biten",
        ("th19", "th19_06") => "Enoko Mitsugashira",
        ("th19", "th19_07") => "Chiyari Tenkajin",
        ("th19", "th19_08") => "Hisami Yomotsu",
        ("th19", "th19_09") => "Zanmu Nippaku",
        ("th19", "th19_10") => "Sanae Kochiya",
        ("th19", "th19_11") => "Ran Yakumo",
        ("th19", "th19_12") => "Aunn Komano",
        ("th19", "th19_13") => "Nazrin",
        ("th19", "th19_14") => "Seiran",
        ("th19", "th19_15") => "Rin Kaenbyou",
        ("th19", "th19_16") => "Tsukasa Kudamaki",
        ("th19", "th19_17") => "Mamizou Futatsuiwa",
        ("th19", "th19_18") => "Yachie Kicchou",
        ("th19", "th19_19") => "Saki Kurokoma",
        ("th19", "th19_20") => "Yuuma Toutetsu",

        // https://www.thpatch.net/wiki/Th20/Music/en
        ("th20", "th20_03") => "Ubame Chirizuka",
        ("th20", "th20_05") => "Chimi Houjuu",
        ("th20", "th20_07") => "Nareko Michigami",
        ("th20", "th20_09") => "Yuiman Asama",
        ("th20", "th20_11") => "Watatsuki no Toyohime",
        ("th20", "th20_13") => "Ariya Iwanaga",
        ("th20", "th20_15") => "Nina Watari",

        // Twilight Frontier's DAT archives use member names from tasofro/titles.rs.
        ("th075", "00a" | "00b") | ("th105", "st10") | ("th123", "st40" | "st99") => "Reimu Hakurei",
        ("th075", "01a" | "01b") | ("th105", "st11") | ("th123", "st41") => "Marisa Kirisame",
        ("th075", "02a" | "02b") | ("th105", "st12") => "Sakuya Izayoi",
        ("th075", "03a" | "03b") | ("th105", "st13") | ("th123", "st42") => "Alice Margatroid",
        ("th075", "04a" | "04b") | ("th105", "st15") | ("th123", "st43") => "Patchouli Knowledge",
        ("th075", "05a" | "05b") | ("th105", "st14") => "Youmu Konpaku",
        ("th075", "06a") | ("th105", "st17") => "Remilia Scarlet",
        ("th075", "07a") | ("th105", "st16") => "Yuyuko Saigyouji",
        ("th075", "08a") | ("th105", "st18") => "Yukari Yakumo",
        ("th075", "09a" | "63") | ("th105", "st19") => "Suika Ibuki",
        ("th105", "st04") => "Iku Nagae",
        ("th105", "st05" | "st06") => "Tenshi Hinanawi",
        ("th105", "st20") => "Reisen Udongein Inaba",
        ("th105", "st21") => "Aya Shameimaru",
        ("th105", "st22") => "Komachi Onozuka",
        ("th123", "st30") => "Sanae Kochiya",
        ("th123", "st31") => "Cirno",
        ("th123", "st32") => "Hong Meiling",
        ("th123", "st33") => "Utsuho Reiuji",
        ("th123", "st34") => "Suwako Moriya",

        // https://thbwiki.cc/东方刚欲异闻/Music
        ("th175", "reimu1") => "Reimu Hakurei",
        ("th175", "marisa1") => "Marisa Kirisame",
        ("th175", "yamame1") => "Yamame Kurodani",
        ("th175", "kogasa1") => "Kogasa Tatara",
        ("th175", "murasa1") => "Minamitsu Murasa",
        ("th175", "kanako1") => "Kanako Yasaka",
        ("th175", "jyoon1") => "Joon Yorigami & Shion Yorigami",
        ("th175", "yuugi1") => "Yuugi Hoshiguma",
        ("th175", "utuho1") => "Utsuho Reiuji",
        ("th175", "niwatari1") => "Kutaka Niwatari",
        ("th175", "flandre1") => "Flandre Scarlet",
        ("th175", "okina1") => "Okina Matara",
        ("th175", "toutetu1" | "toutetu2") => "Yuuma Toutetsu",
        ("th135" | "th155", _) => return fighting_theme(game, title),
        _ => return None,
    })
}

// Trial builds of vs-shooters renumber tracks compared to the full Music Room.
fn versus_title_theme(game: &str, title: &str) -> Option<Option<&'static str>> {
    let title = title.split(['〜', '～', '~', '(', '（']).next()?.trim();
    match game {
        "th09" => match title {
            "春色小径" => Some(Some("Reimu Hakurei")),
            "オリエンタルダークフライト" => Some(Some("Marisa Kirisame")),
            "フラワリングナイト" => Some(Some("Sakuya Izayoi")),
            "東方妖々夢" => Some(Some("Youmu Konpaku")),
            "狂気の瞳" => Some(Some("Reisen Udongein Inaba")),
            "おてんば恋娘の冒険" => Some(Some("Cirno")),
            "幽霊楽団" => Some(Some("Lunasa, Merlin & Lyrica Prismriver")),
            "もう歌しか聞こえない" => Some(Some("Mystia Lorelei")),
            "お宇佐さまの素い幡" => Some(Some("Tewi Inaba")),
            "風神少女" => Some(Some("Aya Shameimaru")),
            "ポイズンボディ" => Some(Some("Medicine Melancholy")),
            "今昔幻想郷" => Some(Some("Yuuka Kazami")),
            "彼岸帰航" => Some(Some("Komachi Onozuka")),
            "六十年目の東方裁判" => Some(Some("Eiki Shiki, Yamaxanadu")),
            "花映塚" | "花の映る塚" | "此岸の塚" | "花は幻想のままに" | "魂の花" => {
                Some(None)
            }
            _ => None,
        },
        "th19" => match title {
            "世界は可愛く出来ている" => Some(Some("Reimu Hakurei")),
            "魔獣スクランブル" => Some(Some("Marisa Kirisame")),
            "鬼は悠久の山に" => Some(Some("Suika Ibuki")),
            "タイニーシャングリラ" => Some(Some("Son Biten")),
            "勇敢で有閑な妖獣" => Some(Some("Enoko Mitsugashira")),
            "吸血怪獣チュパカブラ" => Some(Some("Chiyari Tenkajin")),
            "振り向かない黄泉の道" => Some(Some("Hisami Yomotsu")),
            t if t.starts_with("逸脱者達の無") => Some(Some("Zanmu Nippaku")),
            "少女が見た日本の原風景" => Some(Some("Sanae Kochiya")),
            "妖々跋扈" => Some(Some("Ran Yakumo")),
            "一対の神獣" => Some(Some("Aunn Komano")),
            "春の湊に" => Some(Some("Nazrin")),
            "忘れがたき、よすがの緑" => Some(Some("Seiran")),
            "死体旅行" => Some(Some("Rin Kaenbyou")),
            "待ちわびた逢魔が時" => Some(Some("Tsukasa Kudamaki")),
            "佐渡の二ッ岩" => Some(Some("Mamizou Futatsuiwa")),
            "トータスドラゴン" => Some(Some("Yachie Kicchou")),
            "聖徳太子のペガサス" => Some(Some("Saki Kurokoma")),
            "強欲な獣のメメント" => Some(Some("Yuuma Toutetsu")),
            "獣の知性" | "獣王達の休息" | "獣に知性はあるか" => Some(None),
            _ => None,
        },
        _ => None,
    }
}

// The game catalogs supply the Japanese titles for these two PAK editions.
// https://www.thpatch.net/wiki/Touhou_Patch_Center:List_of_music_themes/en
fn fighting_theme(game: &str, title: &str) -> Option<&'static str> {
    let title = title.split(['〜', '～', '~', '／']).next()?.trim();
    Some(match title {
        "春色小径" | "二色蓮花蝶" => "Reimu Hakurei",
        "メイガスナイト" | "恋色マスタースパーク" => "Marisa Kirisame",
        "時代親父とハイカラ少女" => "Ichirin Kumoi & Unzan",
        "感情の摩天楼" => "Byakuren Hijiri",
        "大神神話伝" => "Mononobe no Futo",
        "聖徳伝説" => "Toyosatomimi no Miko",
        "芥川龍之介の河童" => "Nitori Kawashiro",
        "ハルトマンの妖怪少女" => "Koishi Komeiji",
        "佐渡の二ッ岩" | "幻想郷の二ッ岩" => "Mamizou Futatsuiwa",
        "亡失のエモーション" => "Hata no Kokoro",
        "月まで届け、不死の煙" if game == "th155" => "Fujiwara no Mokou",
        "輝く針の小人族" if game == "th155" => "Shinmyoumaru Sukuna",
        "華狭間のバトルフィールド" if game == "th155" => "Kasen Ibaraki",
        "ラストオカルティズム" if game == "th155" => "Sumireko Usami",
        "狂気の瞳" if game == "th155" => "Reisen Udongein Inaba",
        "永遠の春夢" if game == "th155" => "Doremy Sweet",
        "有頂天変" if game == "th155" => "Tenshi Hinanawi",
        "夜が降りてくる" | "憑坐は夢と現の間に" if game == "th155" => {
            "Yukari Yakumo"
        }
        title if game == "th155" && title.starts_with("今宵は飄逸なエゴイスト") => {
            "Joon Yorigami & Shion Yorigami"
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{arrangements, bgm, pc98, search::TrackIndex, themes};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    fn archive_entry(
        archive: &str,
        name: &str,
        title: Option<&str>,
        music_room_number: Option<u16>,
    ) -> PlaylistEntry {
        let mut track = bgm::Track::wave(name.to_owned(), 0, 16, 2, 44_100, None).unwrap();
        track.title = title.map(str::to_owned);
        track.music_room_number = music_room_number;
        PlaylistEntry::Archive {
            path: Arc::from(Path::new(archive)),
            track: Arc::new(track),
            alternate: None,
        }
    }

    fn pc98_entry(image: &str, name: &str) -> PlaylistEntry {
        PlaylistEntry::Pc98 {
            path: PathBuf::from(image),
            score: pc98::Score {
                name: name.to_owned(),
                title: None,
                commentary: None,
                data: Default::default(),
                preview: Default::default(),
            },
        }
    }

    #[test]
    fn resolves_scrambled_th09_filenames_with_and_without_japanese_titles() {
        let cases = [
            ("th09_00.wav", 1, "花映塚　～ Higan Retour", None),
            ("th09_17.wav", 2, "春色小径　～ Colorful Path", Some("Reimu Hakurei")),
            ("th09_01.wav", 3, "オリエンタルダークフライト", Some("Marisa Kirisame")),
            ("th09_02.wav", 4, "フラワリングナイト", Some("Sakuya Izayoi")),
            ("th09_18.wav", 5, "東方妖々夢　～ Ancient Temple", Some("Youmu Konpaku")),
            ("th09_06.wav", 6, "狂気の瞳　～ Invisible Full Moon", Some("Reisen Udongein Inaba")),
            ("th09_05.wav", 7, "おてんば恋娘の冒険", Some("Cirno")),
            ("th09_08.wav", 8, "幽霊楽団　～ Phantom Ensemble", Some("Lunasa, Merlin & Lyrica Prismriver")),
            ("th09_07.wav", 9, "もう歌しか聞こえない　～ Flower Mix", Some("Mystia Lorelei")),
            ("th09_10.wav", 10, "お宇佐さまの素い幡", Some("Tewi Inaba")),
            ("th09_19.wav", 11, "風神少女 (Short Version)", Some("Aya Shameimaru")),
            ("th09_12.wav", 12, "ポイズンボディ　～ Forsaken Doll", Some("Medicine Melancholy")),
            ("th09_13.wav", 13, "今昔幻想郷　～ Flower Land", Some("Yuuka Kazami")),
            ("th09_09.wav", 14, "彼岸帰航　～ Riverside View", Some("Komachi Onozuka")),
            ("th09_11.wav", 15, "六十年目の東方裁判　～ Fate of Sixty Years", Some("Eiki Shiki, Yamaxanadu")),
            ("th09_15.wav", 17, "此岸の塚", None),
            ("th09_14.wav", 18, "花は幻想のままに", None),
        ];

        for (file, slot, ja_title, expected) in cases {
            let ja_entry = archive_entry("thbgm.dat", file, Some(ja_title), Some(slot));
            assert_eq!(for_entry(&ja_entry), expected, "{file} (No.{slot}, jp)");

            let bare_entry = archive_entry("thbgm.dat", file, None, Some(slot));
            assert_eq!(for_entry(&bare_entry), expected, "{file} (No.{slot}, bare)");
        }
    }

    #[test]
    fn resolves_scrambled_th07_and_th08_music_room_numbers() {
        for (file, slot, expected) in [
            ("th07_14.wav", 19, None),
            ("th07_16.wav", 14, Some("Yuyuko Saigyouji")),
            ("th07_18.wav", 16, Some("Ran Yakumo")),
            ("th07_20.wav", 18, Some("Yukari Yakumo")),
            ("th08_16.wav", 19, None),
            ("th08_18.wav", 17, None),
            ("th08_19.wav", 18, Some("Fujiwara no Mokou")),
        ] {
            let entry = archive_entry("thbgm.dat", file, None, Some(slot));
            assert_eq!(for_entry(&entry), expected, "{file} (No.{slot})");
        }
    }

    #[test]
    fn resolves_th19_full_and_trial_tracks() {
        assert_eq!(
            for_entry(&archive_entry("thbgm.dat", "th19_05.wav", None, Some(4))),
            Some("Suika Ibuki")
        );
        // Trial builds renumber No.4+ relative to the full Music Room.
        for (slot, title, expected) in [
            (4, "少女が見た日本の原風景", Some("Sanae Kochiya")),
            (5, "妖々跋扈　～ Who done it!", Some("Ran Yakumo")),
            (6, "一対の神獣", Some("Aunn Komano")),
        ] {
            let entry = archive_entry(
                "thbgm_tr.dat",
                &format!("th19_{slot:02}.wav"),
                Some(title),
                Some(slot),
            );
            assert_eq!(for_entry(&entry), expected, "trial No.{slot} {title}");
        }
    }

    #[test]
    fn distinguishes_th128_extra_boss_from_players_score() {
        let extra = archive_entry("thbgm.dat", "th12.8_08.wav", None, Some(8));
        let score = archive_entry("thbgm.dat", "th128_08.wav", None, None);
        assert_eq!(for_entry(&extra), Some("Marisa Kirisame"));
        assert_eq!(for_entry(&score), None);
    }

    #[test]
    fn resolves_pc98_and_th123_themes() {
        for (image, score, expected) in [
            ("th01j.hdi", "st0.mdt", Some("Reimu Hakurei")),
            ("th02j.hdi", "stage1.m", None),
            ("th02j.hdi", "stage3.m", None),
            ("th02j.hdi", "boss1.m", Some("Rika")),
            ("th02j.hdi", "boss2.m", None),
            ("th02j.hdi", "boss3.m", Some("Marisa Kirisame")),
            ("th02j.hdi", "boss4.m", Some("Meira")),
            ("th02j.hdi", "mima.m", Some("Mima")),
            ("th02j.hdi", "boss5.m", Some("Rika")),
            ("th03j.hdi", "00mm.m", Some("Reimu Hakurei")),
            ("th03j.hdi", "01mm.m", Some("Mima")),
            ("th03j.hdi", "02mm.m", Some("Marisa Kirisame")),
            ("th03j.hdi", "03mm.m", Some("Ellen")),
            ("th03j.hdi", "04mm.m", Some("Kotohime")),
            ("th03j.hdi", "05mm.m", Some("Kana Anaberal")),
            ("th03j.hdi", "06mm.m", Some("Rikako Asakura")),
            ("th03j.hdi", "07mm.m", Some("Chiyuri Kitashirakawa")),
            ("th03j.hdi", "08mm.m", Some("Yumemi Okazaki")),
            ("th04j.hdi", "st00b.m", Some("Orange")),
            ("th04j.hdi", "st01b.m", Some("Kurumi")),
            ("th04j.hdi", "st02b.m", Some("Elly")),
            ("th04j.hdi", "st03b.m", Some("Marisa Kirisame")),
            ("th04j.hdi", "st03c.m", Some("Reimu Hakurei")),
            ("th04j.hdi", "st04b.m", Some("Yuuka Kazami")),
            ("th04j.hdi", "st05b.m", Some("Yuuka Kazami")),
            ("th04j.hdi", "st06b.m", Some("Mugetsu")),
            ("th04j.hdi", "st06c.m", Some("Gengetsu")),
            ("th05j.hdi", "r_01.m", Some("Reimu Hakurei")),
            ("th05j.hdi", "h_st00b.m", Some("Rika")),
            ("th05j.hdi", "h_st01b.m", Some("Meira")),
            ("th05j.hdi", "h_st03b.m", Some("Marisa Kirisame")),
            ("th05j.hdi", "h_st04b.m", Some("Mima")),
            ("th05j.hdi", "h_st05b.m", Some("Rika")),
            ("th05j.hdi", "y_00mm.m", Some("Reimu Hakurei")),
            ("th05j.hdi", "y_08mm.m", Some("Yumemi Okazaki")),
            ("th05j.hdi", "g_st03b.m", Some("Marisa Kirisame")),
            ("th05j.hdi", "g_st03c.m", Some("Reimu Hakurei")),
            ("th05j.hdi", "g_st06c.m", Some("Gengetsu")),
        ] {
            let entry = pc98_entry(image, score);
            assert_eq!(for_entry(&entry), expected, "{image}:{score}");
        }

        assert_eq!(
            for_entry(&archive_entry("th123b.dat", "st40.ogg", None, None)),
            Some("Reimu Hakurei")
        );
    }

    #[test]
    fn search_themes_and_arrangements_use_music_room_slot_for_th09() {
        let flowering = archive_entry(
            "thbgm.dat",
            "th09_02.wav",
            Some("フラワリングナイト"),
            Some(4),
        );
        let deaf = archive_entry(
            "thbgm.dat",
            "th09_07.wav",
            Some("もう歌しか聞こえない　～ Flower Mix"),
            Some(9),
        );
        let index = TrackIndex::for_game(
            PathBuf::from("th09"),
            vec![flowering.clone(), deaf.clone()].into(),
            &crate::music_room::MusicRoom::default(),
        );

        assert_eq!(index.matches("Sakuya Izayoi"), [(0, 0)]);
        assert_eq!(index.matches("Mystia Lorelei"), [(0, 1)]);
        assert!(index.matches("Cirno").is_empty());
        assert!(index.matches("Adventure of the Lovestruck Tomboy").is_empty());

        let (game, track) = flowering.music_room_key().unwrap();
        assert_eq!(
            themes::version_for((&game, &track)).map(|v| v.title),
            Some("Flowering Night")
        );
        let (catalog, _) = arrangements::Catalog::load();
        assert!(catalog
            .for_track(&flowering)
            .any(|record| record.title == "Night of Nights"));
    }
}
