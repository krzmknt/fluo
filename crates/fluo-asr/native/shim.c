// whisper.cpp の C の関数を呼ぶ薄い包み。
//
// whisper.cpp は、推論の条件を大きな構造体(whisper_full_params など)の値渡しで受け取る。
// その構造体の並びを Rust 側に写すと、whisper.cpp を新しい版へ替えるたびに壊れうるので、
// 構造体に触る部分だけをここに置き、Rust からは単純な引数の関数として呼ぶ。

#include <stdbool.h>
#include <stddef.h>

#include "whisper.h"

// 音声認識モデルのファイルを読み込む。Apple Silicon の GPU(Metal)で推論する。
// 読み込めなければ NULL を返す。
struct whisper_context * fluo_whisper_load(const char * path) {
    struct whisper_context_params params = whisper_context_default_params();
    params.use_gpu = true;
    return whisper_init_from_file_with_params(path, params);
}

// 書き起こした区間の、文字の確からしさの平均(0.0 から 1.0)。
// 区間の文字(特別な印を除く)それぞれに音声認識モデルが付けた確率の平均で、
// 無音や雑音から書き起こした区間では低くなる。文字がなければ 0.0。
float fluo_whisper_segment_confidence(struct whisper_context * ctx, int i_segment) {
    const int n_tokens = whisper_full_n_tokens(ctx, i_segment);
    const whisper_token eot = whisper_token_eot(ctx);
    double sum = 0.0;
    int count = 0;
    for (int i = 0; i < n_tokens; i++) {
        const whisper_token_data data = whisper_full_get_token_data(ctx, i_segment, i);
        if (data.id >= eot) {
            continue;
        }
        sum += data.p;
        count++;
    }
    return count > 0 ? (float) (sum / count) : 0.0f;
}

// 中断の合図を読む。whisper.cpp は推論の段ごとに呼び、真なら推論を止めて失敗を返す。
// user_data は Rust の AtomicBool(bool と同じ並び)を指す。
static bool fluo_whisper_should_abort(void * user_data) {
    return __atomic_load_n((const bool *) user_data, __ATOMIC_SEQ_CST);
}

// 音声(16 kHz、モノラル)を日本語として書き起こす。0 が成功。
// 結果は whisper_full_n_segments などで読む。
// prompt は手がかりの文字列(なければ NULL)。abort は中断の合図(なければ NULL)で、
// 推論のあいだに真になると、推論を止めて 0 でない値を返す。
//
// 呼ぶ側は、発話を 30 秒に収まる長さに分けてから渡す(src/chunk.rs)。30 秒を超える音声も
// 受け付けるが、蒸留した音声認識モデルでは後ろの区間が抜け落ちることがある。
//
// light が真なら、途中経過のための軽い設定にする: 候補を 1 つだけ追う探し方(貪欲法)。
// 途中経過は貼り付ける文に使わないので、語の取り違えが少し増えても速さを取る。
int fluo_whisper_run(
        struct whisper_context * ctx,
        const float * samples,
        int n_samples,
        const char * prompt,
        int n_threads,
        const bool * abort,
        bool light) {
    // 録音を終えた後は、候補を 5 つ並べて追う探し方(ビーム探索)にする。候補を 1 つだけ追う
    // 探し方(貪欲法)は、早い段で選んだ語を後から直せず、似た音の別の語(「多ボタンの」を
    // 「滝の」)や文末の取り違え(「ですよね」を「ですよし」)が残りやすい。
    struct whisper_full_params params = whisper_full_default_params(
        light ? WHISPER_SAMPLING_GREEDY : WHISPER_SAMPLING_BEAM_SEARCH);
    if (light) {
        params.greedy.best_of = 1;
        // 温度を上げてのやり直し(失敗とみた回を最大 5 回やり直す)をしない。
        params.temperature_inc = 0.0f;    } else {
        params.beam_search.beam_size = 5;
    }

    params.n_threads = n_threads;

    params.language        = "ja";
    params.detect_language = false;
    params.translate       = false;

    // 発話ごとに独立に書き起こす(前の発話の結果を引き継がない)。
    params.no_context = true;

    params.print_special    = false;
    params.print_progress   = false;
    params.print_realtime   = false;
    params.print_timestamps = false;

    // 無音や雑音に対する書き起こしを減らす。
    params.suppress_blank = true;
    params.suppress_nst   = true;

    if (prompt != NULL && prompt[0] != '\0') {
        params.initial_prompt = prompt;
        // 30 秒を超える音声が渡されたときも、後ろの区間まで手がかりを効かせる。
        params.carry_initial_prompt = true;
    }

    if (abort != NULL) {
        params.abort_callback           = fluo_whisper_should_abort;
        params.abort_callback_user_data = (void *) abort;
    }

    return whisper_full(ctx, params, samples, n_samples);
}
