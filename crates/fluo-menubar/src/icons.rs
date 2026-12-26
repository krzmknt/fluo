//! メニューバーの絵。状態ごとの SVG(`assets/`)を、起動時に点の並びへ変える。
//!
//! 絵は黒 1 色と透明だけで描く。メニューバーは絵の透明でない部分だけを使い、
//! 明るい表示では暗い色、暗い表示では明るい色で塗るので、どちらでも見える。
//! 状態は色ではなく形の違いで示す。

use fluo_core::State;
use resvg::{tiny_skia, usvg};

/// 絵の 1 辺の点の数。メニューバーの絵の高さ(18)の 2 倍で、高精細の画面に合わせる。
pub const SIZE: u32 = 36;

/// 点の並び。1 点が赤、緑、青、不透明度の 4 バイト。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 状態の絵の SVG。
pub fn svg(state: State) -> &'static str {
    match state {
        State::Idle => include_str!("../assets/idle.svg"),
        State::Recording => include_str!("../assets/recording.svg"),
        State::Processing => include_str!("../assets/processing.svg"),
        State::Error => include_str!("../assets/error.svg"),
    }
}

/// 状態の絵を点の並びにする。
pub fn bitmap(state: State) -> Result<Bitmap, String> {
    render(svg(state), SIZE)
}

fn render(svg: &str, size: u32) -> Result<Bitmap, String> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
        .map_err(|error| format!("Could not read the SVG: {}", error))?;
    let mut pixmap =
        tiny_skia::Pixmap::new(size, size).ok_or_else(|| "The icon size is 0".to_string())?;
    let scale = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    // 描いた結果は色に不透明度が掛かっているので、掛かっていない形に戻す。
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for pixel in pixmap.pixels() {
        let color = pixel.demultiply();
        rgba.extend_from_slice(&[color.red(), color.green(), color.blue(), color.alpha()]);
    }
    Ok(Bitmap {
        width: size,
        height: size,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATES: [State; 4] = [
        State::Idle,
        State::Recording,
        State::Processing,
        State::Error,
    ];

    #[test]
    fn every_state_has_a_visible_icon() {
        for state in STATES {
            let bitmap = bitmap(state).unwrap();
            assert_eq!(bitmap.rgba.len(), (SIZE * SIZE * 4) as usize);
            let opaque = bitmap.rgba.chunks(4).filter(|pixel| pixel[3] > 128).count();
            let total = (SIZE * SIZE) as usize;
            // 何かが描かれていて、塗りつぶしでもない。
            assert!(opaque > total / 50, "{:?} がほぼ空である", state);
            assert!(opaque < total / 2, "{:?} が塗りつぶしに近い", state);
        }
    }

    #[test]
    fn icons_use_only_black_so_that_they_work_as_a_mask() {
        for state in STATES {
            let bitmap = bitmap(state).unwrap();
            for pixel in bitmap.rgba.chunks(4) {
                if pixel[3] > 0 {
                    assert!(
                        pixel[0] < 8 && pixel[1] < 8 && pixel[2] < 8,
                        "{:?} に黒でない点がある",
                        state
                    );
                }
            }
        }
    }

    #[test]
    fn the_four_states_differ_in_shape() {
        let bitmaps: Vec<Bitmap> = STATES.iter().map(|s| bitmap(*s).unwrap()).collect();
        for (i, a) in bitmaps.iter().enumerate() {
            for b in &bitmaps[i + 1..] {
                let differing = a
                    .rgba
                    .chunks(4)
                    .zip(b.rgba.chunks(4))
                    .filter(|(x, y)| (x[3] > 128) != (y[3] > 128))
                    .count();
                // 形の違いが、絵の 3% 以上ある。
                assert!(differing > (SIZE * SIZE) as usize * 3 / 100);
            }
        }
    }
}
