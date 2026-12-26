//! 押した・離したの通知を、開始・終了の通知に変える。OS を使わない。

use fluo_core::{HotkeyMode, State, Trigger};

/// 組合せの押した・離した・取り消しの通知。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEvent {
    Pressed,
    Released,
    /// 修飾キーだけの組合せを押したまま、別のキーが押された(他のショートカットだった)。
    /// この後、その押下の「離した」は届かない。
    Cancelled,
}

/// 押下式かトグル式かに従って、通知を変える。
///
/// 押しっぱなしのあいだ OS が繰り返し送る「押した」は、最初の 1 回だけを扱う。
///
/// 修飾キーだけの組合せ([`Converter::for_chord`])は、他のショートカットの押し始めと
/// 見分けがつかないので、次のように扱う。
///
/// - 押下式: 押したで開始、離したで終了、取り消しで取り消し(録音を捨てる)。
/// - トグル式: 押して、別のキーを押さずに離したときに切り替える。取り消しは、録音中なら
///   取り消し(録音を捨てる)、そうでなければ何も送らない。
#[derive(Debug)]
pub struct Converter {
    mode: HotkeyMode,
    /// 修飾キーだけの組合せか。
    chord: bool,
    /// 組合せが押されているか。
    down: bool,
}

impl Converter {
    /// 修飾キーと通常のキーの組合せ用。
    pub fn new(mode: HotkeyMode) -> Self {
        Converter {
            mode,
            chord: false,
            down: false,
        }
    }

    /// 修飾キーだけの組合せ用。
    pub fn for_chord(mode: HotkeyMode) -> Self {
        Converter {
            mode,
            chord: true,
            down: false,
        }
    }

    /// トグル式が送る通知。録音中なら終了、そうでなければ開始。
    fn toggle(state: State) -> Trigger {
        if state == State::Recording {
            Trigger::Stop
        } else {
            Trigger::Start
        }
    }

    /// 通知を 1 つ受け取り、制御部へ送る通知があれば返す。
    /// `state` は制御部のいまの状態で、トグル式が次に送る通知を決めるのに使う。
    pub fn on_key(&mut self, event: KeyEvent, state: State) -> Option<Trigger> {
        match event {
            KeyEvent::Pressed => {
                if self.down {
                    // 押しっぱなしの繰り返し。
                    return None;
                }
                self.down = true;
                match self.mode {
                    HotkeyMode::Hold => Some(Trigger::Start),
                    // 修飾キーだけの組合せは、離すまで他のショートカットかどうか分からない。
                    HotkeyMode::Toggle if self.chord => None,
                    HotkeyMode::Toggle => Some(Self::toggle(state)),
                }
            }
            KeyEvent::Released => {
                if !self.down {
                    return None;
                }
                self.down = false;
                match self.mode {
                    HotkeyMode::Hold => Some(Trigger::Stop),
                    HotkeyMode::Toggle if self.chord => Some(Self::toggle(state)),
                    HotkeyMode::Toggle => None,
                }
            }
            KeyEvent::Cancelled => {
                if !self.down {
                    return None;
                }
                self.down = false;
                match self.mode {
                    HotkeyMode::Hold => Some(Trigger::Cancel),
                    HotkeyMode::Toggle if state == State::Recording => Some(Trigger::Cancel),
                    HotkeyMode::Toggle => None,
                }
            }
        }
    }

    /// 登録を外す、またはし直すときに呼ぶ。押下式で押されたままなら、離したの通知が
    /// もう届かないので、終了の通知を返す(録音が終わらなくなるのを防ぐ)。
    pub fn release(&mut self) -> Option<Trigger> {
        let was_down = self.down;
        self.down = false;
        if was_down && self.mode == HotkeyMode::Hold {
            Some(Trigger::Stop)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_sends_start_on_press_and_stop_on_release() {
        let mut converter = Converter::new(HotkeyMode::Hold);
        assert_eq!(
            converter.on_key(KeyEvent::Pressed, State::Idle),
            Some(Trigger::Start)
        );
        assert_eq!(
            converter.on_key(KeyEvent::Released, State::Recording),
            Some(Trigger::Stop)
        );
    }

    #[test]
    fn repeated_press_counts_once() {
        for mode in [HotkeyMode::Hold, HotkeyMode::Toggle] {
            let mut converter = Converter::new(mode);
            assert_eq!(
                converter.on_key(KeyEvent::Pressed, State::Idle),
                Some(Trigger::Start)
            );
            for _ in 0..5 {
                assert_eq!(converter.on_key(KeyEvent::Pressed, State::Recording), None);
            }
        }
    }

    #[test]
    fn release_without_press_is_ignored() {
        let mut converter = Converter::new(HotkeyMode::Hold);
        assert_eq!(converter.on_key(KeyEvent::Released, State::Idle), None);
    }

    #[test]
    fn toggle_alternates_by_state_and_ignores_release() {
        let mut converter = Converter::new(HotkeyMode::Toggle);
        assert_eq!(
            converter.on_key(KeyEvent::Pressed, State::Idle),
            Some(Trigger::Start)
        );
        assert_eq!(converter.on_key(KeyEvent::Released, State::Recording), None);
        assert_eq!(
            converter.on_key(KeyEvent::Pressed, State::Recording),
            Some(Trigger::Stop)
        );
        assert_eq!(
            converter.on_key(KeyEvent::Released, State::Processing),
            None
        );
        // エラーのあいだの押下は開始になる(制御部が待たずに録音を始める)。
        assert_eq!(
            converter.on_key(KeyEvent::Pressed, State::Error),
            Some(Trigger::Start)
        );
    }

    #[test]
    fn chord_hold_cancels_when_another_key_is_pressed() {
        let mut converter = Converter::for_chord(HotkeyMode::Hold);
        assert_eq!(
            converter.on_key(KeyEvent::Pressed, State::Idle),
            Some(Trigger::Start)
        );
        assert_eq!(
            converter.on_key(KeyEvent::Cancelled, State::Recording),
            Some(Trigger::Cancel)
        );
        // 取り消した押下の「離した」は届かないが、届いても捨てる。
        assert_eq!(converter.on_key(KeyEvent::Released, State::Idle), None);
        assert_eq!(converter.on_key(KeyEvent::Cancelled, State::Idle), None);
        // 次の押下は、ふつうに開始と終了になる。
        assert_eq!(
            converter.on_key(KeyEvent::Pressed, State::Idle),
            Some(Trigger::Start)
        );
        assert_eq!(
            converter.on_key(KeyEvent::Released, State::Recording),
            Some(Trigger::Stop)
        );
    }

    #[test]
    fn chord_toggle_switches_on_a_clean_release() {
        let mut converter = Converter::for_chord(HotkeyMode::Toggle);
        assert_eq!(converter.on_key(KeyEvent::Pressed, State::Idle), None);
        assert_eq!(
            converter.on_key(KeyEvent::Released, State::Idle),
            Some(Trigger::Start)
        );
        assert_eq!(converter.on_key(KeyEvent::Pressed, State::Recording), None);
        assert_eq!(
            converter.on_key(KeyEvent::Released, State::Recording),
            Some(Trigger::Stop)
        );
    }

    #[test]
    fn chord_toggle_ignores_other_shortcuts_and_cancels_a_running_recording() {
        let mut converter = Converter::for_chord(HotkeyMode::Toggle);
        // 待機中の他のショートカットは、録音を始めない。
        assert_eq!(converter.on_key(KeyEvent::Pressed, State::Idle), None);
        assert_eq!(converter.on_key(KeyEvent::Cancelled, State::Idle), None);
        assert_eq!(converter.on_key(KeyEvent::Released, State::Idle), None);
        // 録音中の他のショートカットは、録音を取り消す。
        assert_eq!(converter.on_key(KeyEvent::Pressed, State::Recording), None);
        assert_eq!(
            converter.on_key(KeyEvent::Cancelled, State::Recording),
            Some(Trigger::Cancel)
        );
    }

    #[test]
    fn release_on_unregister_stops_a_held_recording() {
        let mut converter = Converter::new(HotkeyMode::Hold);
        converter.on_key(KeyEvent::Pressed, State::Idle);
        assert_eq!(converter.release(), Some(Trigger::Stop));
        assert_eq!(converter.release(), None);
        // 外した後に届いた「離した」は捨てる。
        assert_eq!(converter.on_key(KeyEvent::Released, State::Idle), None);

        let mut converter = Converter::new(HotkeyMode::Toggle);
        converter.on_key(KeyEvent::Pressed, State::Idle);
        assert_eq!(converter.release(), None);
    }
}
