//! クラウド実行。音声認識と LLM 整形を、ローカル実行と同じ呼び口で外部事業者の API に任せる。
//!
//! - 音声認識: Groq(`whisper-large-v3-turbo`)、OpenAI(`gpt-4o-mini-transcribe`、
//!   `gpt-4o-transcribe`、`gpt-transcribe`)。[`create_transcriber`] が作る。
//! - LLM 整形: Anthropic(`claude-haiku-5-5`)。[`create_formatter`] が作る。
//! - API キー: macOS のキーチェーンに置く。[`run_key_command`] が `fluo key …` を実行する。
//! - 利用量の記録: [`monthly_usage`] が、当月にクラウド実行へ送った発話の合計の長さを返す。
//!
//! 通信の約束:
//!
//! - API キーが設定されていない事業者へは、どんな設定でも通信しない(「用意なし」を返す)。
//! - 通信の宛先は、設定で選ばれた事業者の API だけである。利用状況の送信や更新の確認はしない。
//! - 通信には時間の上限がある。音声認識は 1.0 秒に発話 1 秒あたり 0.1 秒を足した長さ、
//!   LLM 整形は 1.8 秒。
//! - 失敗は、通信できない、時間切れ、API キーが無効、利用の上限を区別して返す。
//! - API キー、発話の内容、生テキスト、整形済みテキストは、ログとエラーの文に出さない。

mod asr;
mod http;
mod keys;
mod llm;
mod provider;
mod usage;

#[cfg(test)]
mod mock;
#[cfg(test)]
mod retry_tests;
#[cfg(test)]
mod tests;

use std::io;
use std::sync::Arc;
use std::time::Duration;

use fluo_core::{LlmFormatter, Paths, Transcriber};

pub use keys::KEYCHAIN_SERVICE;
pub use provider::Provider;
pub use usage::USAGE_FILE_NAME;

use provider::{Endpoints, Limits};

/// 音声認識のクラウド実行を作る。常駐アプリが起動時に 1 回呼ぶ。通信はしない。
pub fn create_transcriber(paths: &Paths) -> Box<dyn Transcriber> {
    Box::new(asr::CloudTranscriber::new(
        Arc::new(keys::Keychain::new()),
        Endpoints::official(),
        Limits::default(),
        usage::UsageLog::new(paths),
    ))
}

/// LLM 整形のクラウド実行を作る。常駐アプリが起動時に 1 回呼ぶ。通信はしない。
pub fn create_formatter(paths: &Paths) -> Box<dyn LlmFormatter> {
    let _ = paths;
    Box::new(llm::CloudFormatter::new(
        Arc::new(keys::Keychain::new()),
        Endpoints::official(),
        Limits::default(),
    ))
}

/// `fluo key <引数…>` を実行する。`args` は `key` より後ろの引数。
/// 返す値は、実行ファイルの終了の番号(成功は 0、使い方の誤りは 2、そのほかの失敗は 1)。
///
/// - `set <事業者>`: API キーの入力を受け(画面に写さない)、キーチェーンに置く。
/// - `remove <事業者>`: キーチェーンから消す。
/// - `list`: API キーが設定済みの事業者の名前だけを、1 行に 1 つ、標準出力に出す。
pub fn run_key_command(args: &[String]) -> i32 {
    keys::run(
        args,
        &keys::Keychain::new(),
        &mut keys::read_secret,
        &mut io::stdout(),
        &mut io::stderr(),
    )
}

/// 事業者 `provider`(設定ファイルに書く名前)の API キーが、キーチェーンに設定されているか。
/// 知らない名前、キーチェーンを読めないときは `false`。通信はしない。
///
/// 項目があるかどうかだけを調べ、API キーそのものは読み出さない。常駐アプリが 5 秒ごとに
/// 呼ぶので、読み出しのたびに OS が確認の窓を出す場合(項目を置いたプログラムと署名が違う)
/// でも、窓を出させないためである。
pub fn key_is_set(provider: &str) -> bool {
    match Provider::parse(provider) {
        Some(provider) => keys::Keychain::new().exists(provider),
        None => false,
    }
}

/// 当月(利用者の時刻での月)に、クラウド実行へ送った発話の合計の長さ。
/// 数えるのは、音声認識のクラウド実行へ送った発話である。記録がなければ 0。
pub fn monthly_usage(paths: &Paths) -> Duration {
    usage::UsageLog::new(paths).current_total()
}
