//! 言語モデルの一覧の検査値と大きさを、取得元の記載と照合する。ファイルの中身は取得しない。
//!
//! ```sh
//! cargo run -p fluo-llm --example check_catalog
//! ```
//!
//! 取得元(Hugging Face)は、ファイルの場所への問い合わせに、検査値(`X-Linked-ETag`)と
//! 大きさ(`X-Linked-Size`)を見出しで返す。ログインを求められたら(401、403)、そのモデルは
//! 常駐アプリから取得できない。

use fluo_llm::catalog::MODELS;

fn main() {
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    let mut failures = 0;
    for model in MODELS {
        let response = match agent.head(model.url).call() {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(error) => {
                println!("NG {}: 問い合わせに失敗した: {}", model.name, error);
                failures += 1;
                continue;
            }
        };
        let status = response.status();
        let etag = response
            .header("X-Linked-ETag")
            .unwrap_or("")
            .trim_matches('"')
            .to_string();
        let size = response
            .header("X-Linked-Size")
            .and_then(|value| value.parse::<u64>().ok());
        let ok = (200..400).contains(&status)
            && etag.eq_ignore_ascii_case(model.sha256)
            && size == Some(model.size);
        if !ok {
            failures += 1;
        }
        println!(
            "{} {}({}): 応答 {}、検査値 {}、大きさ {:?}(一覧は {}、{})",
            if ok { "OK" } else { "NG" },
            model.name,
            model.license,
            status,
            etag,
            size,
            model.sha256,
            model.size
        );
    }
    if failures > 0 {
        std::process::exit(1);
    }
}
