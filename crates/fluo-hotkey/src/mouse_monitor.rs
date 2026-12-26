//! 他のアプリへ届くマウスのボタンの押した・離したの写しを、macOS から受け取る。
//!
//! AppKit のグローバルな見張り(`NSEvent` の `addGlobalMonitorForEventsMatchingMask`)を使う。
//! 写しを受け取るだけで、ボタンの操作を止めたり変えたりはしない。マウスの操作の写しは、
//! アクセシビリティ権限も入力監視権限も要らない(権限が要るのはキー操作の写しだけ)。
//! 専用ソフト(Logi Options+ など)が作り直して送るボタンの操作も、ボタンの番号つきで届く。
//!
//! 写しはメインスレッドの待ち受け(常駐アプリのメニューバー表示の待ち受け)が配るので、
//! 作るのも読むのもメインスレッドで行う。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventType};

use crate::keyboard::modifiers_from_flags;
use crate::mouse::MouseEvent;

/// 読まれないまま溜める上限。超えたら古いものから捨てる。
const LIMIT: usize = 256;

pub(crate) struct MouseMonitor {
    queue: Rc<RefCell<VecDeque<MouseEvent>>>,
    token: Option<Retained<AnyObject>>,
}

impl MouseMonitor {
    /// 見張りを始める。OS が見張りを受け付けなかったときは `None`。
    pub(crate) fn start() -> Option<Self> {
        let queue = Rc::new(RefCell::new(VecDeque::new()));
        let sink = Rc::clone(&queue);
        let block = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit が渡す、呼び出しのあいだ有効な通知である。
            let event = unsafe { event.as_ref() };
            let pressed = match event.r#type() {
                NSEventType::LeftMouseDown
                | NSEventType::RightMouseDown
                | NSEventType::OtherMouseDown => true,
                NSEventType::LeftMouseUp
                | NSEventType::RightMouseUp
                | NSEventType::OtherMouseUp => false,
                _ => return,
            };
            let number = event.buttonNumber();
            // 設定ファイルに書けるのは `mouse32` まで。
            if !(0..=31).contains(&number) {
                return;
            }
            let mut queue = sink.borrow_mut();
            if queue.len() >= LIMIT {
                queue.pop_front();
            }
            queue.push_back(MouseEvent {
                button: number as u8 + 1,
                pressed,
                modifiers: modifiers_from_flags(event.modifierFlags().0 as u64),
            });
        });
        let mask = NSEventMask::LeftMouseDown
            | NSEventMask::LeftMouseUp
            | NSEventMask::RightMouseDown
            | NSEventMask::RightMouseUp
            | NSEventMask::OtherMouseDown
            | NSEventMask::OtherMouseUp;
        let token = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &block)?;
        Some(MouseMonitor {
            queue,
            token: Some(token),
        })
    }

    /// 前回から届いた押した・離したを、届いた順に取り出す。
    pub(crate) fn take(&mut self) -> Vec<MouseEvent> {
        self.queue.borrow_mut().drain(..).collect()
    }
}

impl Drop for MouseMonitor {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            // SAFETY: `addGlobalMonitorForEventsMatchingMask` が返した印を 1 回だけ渡す。
            unsafe { NSEvent::removeMonitor(&token) };
        }
    }
}
