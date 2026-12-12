use crate::player::PlaylistEntry;

pub fn subtitle(entry: &PlaylistEntry) -> Option<String> {
    let (game, track) = entry.original_key()?;
    for_track(&game, &track, entry.name()).map(|character| format!("{character}’s theme"))
}

pub fn members(credit: &'static str) -> impl Iterator<Item = &'static str> {
    match credit {
        "Lunasa, Merlin & Lyrica Prismriver" => {
            "Lunasa Prismriver & Merlin Prismriver & Lyrica Prismriver"
        }
        "Mai & Satono" => "Mai Teireida & Satono Nishida",
        _ => credit,
    }
    .split(" & ")
}

pub fn for_track(game: &str, track: &str, title: &str) -> Option<&'static str> {
    Some(match (game, track) {
        // https://thbwiki.cc/东方灵异传/Music
        ("th01", "st0") => "Reimu Hakurei",

        // PC-98 score filenames follow the Music Room entries handled in pc98.rs.
        // Character assignments follow the games' Music Room track lists.
        // https://www.thpatch.net/wiki/Touhou_Patch_Center:List_of_music_themes/en
        ("th02", "stage1") => "Rika",
        ("th02", "stage3") => "Meira",
        ("th02", "boss1" | "mima") => "Mima",
        ("th02", "boss2") => "Marisa Kirisame",

        ("th03", "y_00mm") => "Reimu Hakurei",
        ("th03", "y_01mm") => "Mima",
        ("th03", "y_02mm") => "Marisa Kirisame",
        ("th03", "y_03mm") => "Ellen",
        ("th03", "y_04mm") => "Kotohime",
        ("th03", "y_05mm") => "Kana Anaberal",
        ("th03", "y_06mm") => "Rikako Asakura",
        ("th03", "y_07mm") => "Chiyuri Kitashirakawa",
        ("th03", "y_08mm") => "Yumemi Okazaki",

        ("th04", "g_st00b") => "Orange",
        ("th04", "g_st01b") => "Kurumi",
        ("th04", "g_st02b") => "Elly",
        ("th04", "g_st03b") => "Reimu Hakurei",
        ("th04", "g_st06b" | "st06b") => "Mugetsu",
        ("th04", "g_st06c" | "st06c") => "Gengetsu",
        ("th04", "g_st03c") => "Marisa Kirisame",
        ("th04", "g_st04b" | "g_st05b") => "Yuuka Kazami",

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
        ("th075", "00a" | "00b") | ("th105", "st10") | ("th123", "st99") => "Reimu Hakurei",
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
