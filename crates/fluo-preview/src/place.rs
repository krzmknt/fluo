//! 途中経過の表示を置く位置と大きさの上限を決め、動かした位置を覚える。OS を使わない。
//!
//! - 位置は画面の 9 箇所([`Spot`]: 左・中央・右 と 上・中央・下 の組合せ)のどれかに吸い付く。
//!   箇所は画面の使える範囲(メニューバーと Dock を除いた範囲)の中で決めるので、画面の大きさや
//!   画面そのものが変わっても同じ箇所に出る。
//! - ドラッグして離すと、離した画面の 9 箇所のうち一番近い箇所へ移る([`nearest`])。
//! - 高さが伸びる向きは箇所に合わせる。下の段は下端を、上の段は上端を、中央の段は上下の中央を
//!   動かさずに伸びる([`origin`])。
//! - 覚えた箇所がなければ、下端の中央に置く。
//! - どの画面でも、表示が使える範囲の外へはみ出さないように寄せる。
//! - 箇所と、離した画面の番号を、データのディレクトリのファイル([`FILE_NAME`])に 1 行で書く。
//!   途中経過は書かない。

use std::fs;
use std::path::Path;

/// 動かした位置を覚えるファイルの名前(データのディレクトリの下)。
pub const FILE_NAME: &str = "preview-position.txt";

/// 使える範囲の端から箇所までの距離(ポイント)。
pub const MARGIN: f64 = 24.0;
/// 使える範囲の端から最低限あける距離(ポイント)。箇所に置いても入りきらないときに効く。
pub const EDGE_GAP: f64 = 8.0;
/// 表示の幅の上限(ポイント)。[`MAX_WIDTH_RATIO`] の方が狭ければそちらに合わせる。
pub const MAX_WIDTH: f64 = 672.0;
/// 表示の幅の上限は、使える範囲の幅のこの割合までにする。
pub const MAX_WIDTH_RATIO: f64 = 0.75;

/// 左下を原点とする長方形(macOS の画面の座標)。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 横の位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Left,
    Center,
    Right,
}

/// 縦の位置(段)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Top,
    Middle,
    Bottom,
}

/// 画面の 9 箇所のひとつ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub column: Column,
    pub row: Row,
}

impl Default for Spot {
    /// 下端の中央。
    fn default() -> Self {
        Spot {
            column: Column::Center,
            row: Row::Bottom,
        }
    }
}

const COLUMNS: [(Column, &str); 3] = [
    (Column::Left, "left"),
    (Column::Center, "center"),
    (Column::Right, "right"),
];
const ROWS: [(Row, &str); 3] = [
    (Row::Top, "top"),
    (Row::Middle, "middle"),
    (Row::Bottom, "bottom"),
];

impl Spot {
    /// 9 箇所のすべて。
    pub fn all() -> impl Iterator<Item = Spot> {
        ROWS.iter().flat_map(|(row, _)| {
            COLUMNS.iter().map(move |(column, _)| Spot {
                column: *column,
                row: *row,
            })
        })
    }

    /// ファイルに書く名前(例: `bottom-center`)。
    pub fn name(self) -> String {
        let row = ROWS.iter().find(|(row, _)| *row == self.row).map(|r| r.1);
        let column = COLUMNS
            .iter()
            .find(|(column, _)| *column == self.column)
            .map(|c| c.1);
        format!("{}-{}", row.unwrap_or("bottom"), column.unwrap_or("center"))
    }

    /// 名前から引く。
    pub fn from_name(name: &str) -> Option<Spot> {
        Spot::all().find(|spot| spot.name() == name)
    }
}

/// 覚えている位置。箇所と、離した画面の番号(分からなければ `None`)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Kept {
    pub spot: Spot,
    pub screen: Option<u32>,
}

/// 使える範囲 `visible` に置ける表示の大きさの上限(幅、高さ)。幅は [`MAX_WIDTH`] と使える
/// 範囲の幅の [`MAX_WIDTH_RATIO`] の狭い方、高さは使える範囲の高さから上下に [`EDGE_GAP`] を
/// 引いた分(行数の上限はない)。
pub fn max_size(visible: Rect) -> (f64, f64) {
    let width = MAX_WIDTH
        .min(visible.width * MAX_WIDTH_RATIO)
        .min(visible.width - EDGE_GAP * 2.0)
        .max(1.0);
    let height = (visible.height - EDGE_GAP * 2.0).max(1.0);
    (width, height)
}

/// 大きさ `width` x `height` の表示を、使える範囲 `visible` の箇所 `spot` に置く左下の位置。
/// はみ出さないように使える範囲の中へ寄せる。
pub fn origin(spot: Spot, width: f64, height: f64, visible: Rect) -> (f64, f64) {
    let x = match spot.column {
        Column::Left => visible.x + MARGIN,
        Column::Center => visible.x + (visible.width - width) / 2.0,
        Column::Right => visible.x + visible.width - MARGIN - width,
    };
    let y = match spot.row {
        Row::Bottom => visible.y + MARGIN,
        Row::Middle => visible.y + (visible.height - height) / 2.0,
        Row::Top => visible.y + visible.height - MARGIN - height,
    };
    let x = fit(x, width, visible.x, visible.width);
    let y = fit(y, height, visible.y, visible.height);
    (x.round(), y.round())
}

/// 1 つの向きで、`start` から長さ `length` の範囲を、`low` から `span` の範囲の内側
/// (端から [`EDGE_GAP`] あけて)へ寄せる。入りきらなければ中央に置く。
fn fit(start: f64, length: f64, low: f64, span: f64) -> f64 {
    let min = low + EDGE_GAP;
    let max = low + span - EDGE_GAP - length;
    if max < min {
        return low + (span - length) / 2.0;
    }
    start.clamp(min, max)
}

/// 表示が `frame` にあるとき、使える範囲 `visible` の 9 箇所のうち一番近い箇所。
/// 各箇所に同じ大きさで置いたときの中心と、いまの中心の距離で比べる。
pub fn nearest(frame: Rect, visible: Rect) -> Spot {
    let center = (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0);
    let distance = |spot: Spot| {
        let (x, y) = origin(spot, frame.width, frame.height, visible);
        let dx = x + frame.width / 2.0 - center.0;
        let dy = y + frame.height / 2.0 - center.1;
        dx * dx + dy * dy
    };
    Spot::all()
        .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
        .unwrap_or_default()
}

/// ファイルの中身から位置を読む。読めなければ `None`(下端の中央に置く)。
/// 前の版の「割合 2 つ」の書き方は、近い箇所に読み替える。
pub fn parse(text: &str) -> Option<Kept> {
    let words: Vec<&str> = text.split_whitespace().collect();
    match words.as_slice() {
        [name] => Some(Kept {
            spot: Spot::from_name(name)?,
            screen: None,
        }),
        [name, screen] if Spot::from_name(name).is_some() => Some(Kept {
            spot: Spot::from_name(name)?,
            screen: Some(screen.parse().ok()?),
        }),
        [x, y] => {
            let x: f64 = x.parse().ok()?;
            let y: f64 = y.parse().ok()?;
            let valid = |value: f64| value.is_finite() && (0.0..=1.0).contains(&value);
            if !(valid(x) && valid(y)) {
                return None;
            }
            let third = |value: f64| (value * 3.0).floor().min(2.0) as usize;
            let column = COLUMNS[third(x)].0;
            let row = [Row::Bottom, Row::Middle, Row::Top][third(y)];
            Some(Kept {
                spot: Spot { column, row },
                screen: None,
            })
        }
        _ => None,
    }
}

/// ファイルに書く中身。
pub fn format(kept: Kept) -> String {
    match kept.screen {
        Some(screen) => format!("{} {}\n", kept.spot.name(), screen),
        None => format!("{}\n", kept.spot.name()),
    }
}

/// 覚えた位置を読む。ファイルがない、読めないときは `None`。
pub fn load(path: &Path) -> Option<Kept> {
    fs::read_to_string(path).ok().and_then(|text| parse(&text))
}

/// 位置を書く。
pub fn save(path: &Path, kept: Kept) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, format(kept))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(width: f64, height: f64) -> Rect {
        Rect {
            x: 0.0,
            y: 80.0,
            width,
            height,
        }
    }

    fn spot(row: Row, column: Column) -> Spot {
        Spot { column, row }
    }

    #[test]
    fn default_is_bottom_center() {
        let visible = screen(1440.0, 820.0);
        assert_eq!(
            origin(Spot::default(), 400.0, 60.0, visible),
            (520.0, 80.0 + MARGIN)
        );
    }

    #[test]
    fn the_nine_spots_sit_at_the_edges_and_the_center() {
        let visible = screen(1440.0, 820.0);
        let (w, h) = (400.0, 60.0);
        let top = 80.0 + 820.0 - MARGIN - h;
        assert_eq!(
            origin(spot(Row::Top, Column::Left), w, h, visible),
            (MARGIN, top)
        );
        assert_eq!(
            origin(spot(Row::Top, Column::Right), w, h, visible),
            (1440.0 - MARGIN - w, top)
        );
        assert_eq!(
            origin(spot(Row::Middle, Column::Center), w, h, visible),
            (520.0, 80.0 + 380.0)
        );
        assert_eq!(
            origin(spot(Row::Bottom, Column::Left), w, h, visible),
            (MARGIN, 80.0 + MARGIN)
        );
    }

    #[test]
    fn growing_keeps_the_edge_of_the_row() {
        let visible = screen(1440.0, 820.0);
        // 下の段は下端を保って上へ伸びる。
        let bottom = spot(Row::Bottom, Column::Center);
        assert_eq!(
            origin(bottom, 400.0, 34.0, visible).1,
            origin(bottom, 400.0, 114.0, visible).1
        );
        // 上の段は上端を保って下へ伸びる。
        let top = spot(Row::Top, Column::Right);
        let (_, y_small) = origin(top, 400.0, 34.0, visible);
        let (_, y_large) = origin(top, 400.0, 114.0, visible);
        assert_eq!(y_small + 34.0, y_large + 114.0);
        // 中央の段は上下の中央を保って上下へ伸びる。
        let middle = spot(Row::Middle, Column::Left);
        let (_, y_small) = origin(middle, 400.0, 34.0, visible);
        let (_, y_large) = origin(middle, 400.0, 114.0, visible);
        assert_eq!(y_small + 17.0, y_large + 57.0);
    }

    #[test]
    fn the_same_spot_on_another_screen_size_stays_inside() {
        for spot in Spot::all() {
            for visible in [
                screen(2560.0, 1360.0),
                screen(1280.0, 720.0),
                screen(400.0, 300.0),
            ] {
                // 幅と高さが上限いっぱいでもはみ出さない。
                let (w, max_h) = max_size(visible);
                let (x, y) = origin(spot, w, max_h, visible);
                assert!(x >= visible.x + EDGE_GAP && x + w <= visible.x + visible.width - EDGE_GAP);
                assert!(
                    y >= visible.y + EDGE_GAP && y + max_h <= visible.y + visible.height - EDGE_GAP
                );
                let h = 114.0;
                let (x, y) = origin(spot, w, h, visible);
                assert!(x >= visible.x + EDGE_GAP && x + w <= visible.x + visible.width - EDGE_GAP);
                assert!(
                    y >= visible.y + EDGE_GAP && y + h <= visible.y + visible.height - EDGE_GAP
                );
                // 箇所どうしが重ならない大きさの画面では、置いた箇所が一番近い箇所として選ばれる。
                if visible.width > 1000.0 {
                    let frame = Rect {
                        x,
                        y,
                        width: w,
                        height: h,
                    };
                    assert_eq!(nearest(frame, visible), spot);
                }
            }
        }
    }

    #[test]
    fn releasing_snaps_to_the_nearest_spot() {
        let visible = screen(1440.0, 820.0);
        let at = |x: f64, y: f64| Rect {
            x,
            y,
            width: 400.0,
            height: 60.0,
        };
        assert_eq!(
            nearest(at(1000.0, 780.0), visible),
            spot(Row::Top, Column::Right)
        );
        assert_eq!(
            nearest(at(30.0, 500.0), visible),
            spot(Row::Middle, Column::Left)
        );
        assert_eq!(
            nearest(at(480.0, 90.0), visible),
            spot(Row::Bottom, Column::Center)
        );
        // 画面の外へはみ出して離しても、一番近い箇所に入る。
        assert_eq!(
            nearest(at(1300.0, -40.0), visible),
            spot(Row::Bottom, Column::Right)
        );
    }

    #[test]
    fn max_size_follows_narrow_screens() {
        // 広い画面では 672 ポイント(前の 448 ポイントの 1.5 倍)、高さは画面いっぱいまで。
        assert_eq!(max_size(screen(1440.0, 800.0)), (MAX_WIDTH, 784.0));
        // 狭い画面では使える範囲の幅の 75% まで。
        assert_eq!(max_size(screen(800.0, 600.0)), (600.0, 584.0));
        assert_eq!(max_size(screen(400.0, 400.0)), (300.0, 384.0));
    }

    #[test]
    fn the_file_round_trips() {
        for spot in Spot::all() {
            for screen in [None, Some(69733632)] {
                let kept = Kept { spot, screen };
                assert_eq!(parse(&format(kept)), Some(kept));
            }
        }
        // 前の版の割合は近い箇所に読み替える。
        assert_eq!(
            parse("0.9000 0.9500\n").map(|kept| kept.spot),
            Some(spot(Row::Top, Column::Right))
        );
        assert_eq!(
            parse("0.5 0.0").map(|kept| kept.spot),
            Some(Spot::default())
        );
        for wrong in [
            "",
            "0.5",
            "0.5 x",
            "0.5 1.5",
            "-0.1 0.5",
            "0.5 0.5 0.5",
            "NaN 0.5",
            "top",
            "top-left x",
            "top-left 1 2",
        ] {
            assert_eq!(parse(wrong), None, "読めてしまう: {}", wrong);
        }
    }

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("fluo-preview-place-{}", std::process::id()));
        let path = dir.join("nested").join(FILE_NAME);
        assert_eq!(load(&path), None);
        let kept = Kept {
            spot: spot(Row::Top, Column::Left),
            screen: Some(2),
        };
        save(&path, kept).unwrap();
        assert_eq!(load(&path), Some(kept));
        let _ = fs::remove_dir_all(&dir);
    }
}
