//! API キーと、その置き場所(macOS のキーチェーン)、`fluo key …` のコマンド。
//!
//! API キーは [`ApiKey`] に包んで運ぶ。`Debug` は中身を出さず、`Display` は持たない。
//! 中身を取り出すのは、通信の見出し(ヘッダー)に入れるときと、キーチェーンに置くときだけである。
//!
//! キーチェーンでは、サービスの名前を [`KEYCHAIN_SERVICE`]、アカウントの名前を事業者の名前
//! (`groq`、`openai`、`anthropic`)とした項目に置く。

use std::fmt;
use std::io::{self, BufRead, IsTerminal, Write};

use crate::provider::{quoted, Provider};

/// キーチェーンの項目のサービスの名前。
pub const KEYCHAIN_SERVICE: &str = "fluo";

/// API キー。
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// 入力された文字列から作る。前後の空白と改行は落とす。
    /// 空のもの、空白や制御文字や ASCII でない文字を含むものは受け付けない。
    pub fn parse(input: &str) -> Result<ApiKey, &'static str> {
        let key = input.trim();
        if key.is_empty() {
            return Err("The API key is empty");
        }
        if !key.chars().all(|c| c.is_ascii_graphic()) {
            return Err("The API key contains spaces or characters that cannot be used");
        }
        Ok(ApiKey(key.to_string()))
    }

    /// 中身。通信の見出しとキーチェーンにだけ渡す。
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    /// 文字列に API キーが写っていれば伏せる。
    pub(crate) fn scrub(&self, text: &str) -> String {
        text.replace(&self.0, "***")
    }
}

impl fmt::Debug for ApiKey {
    /// 中身を出さない。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ApiKey(***)")
    }
}

/// API キーの置き場所の失敗。文に API キーは入らない。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyStoreError(pub String);

/// API キーの置き場所。
pub trait KeyStore: Send + Sync {
    /// 事業者の API キーを読む。設定されていなければ `None`。
    fn get(&self, provider: Provider) -> Result<Option<ApiKey>, KeyStoreError>;

    /// 事業者の API キーを置く。すでにあれば置き換える。
    fn set(&self, provider: Provider, key: &ApiKey) -> Result<(), KeyStoreError>;

    /// 事業者の API キーを消す。消したら `true`、もともとなければ `false`。
    fn remove(&self, provider: Provider) -> Result<bool, KeyStoreError>;
}

/// macOS のキーチェーン。
pub struct Keychain {
    service: String,
}

impl Keychain {
    pub fn new() -> Keychain {
        Keychain::with_service(KEYCHAIN_SERVICE)
    }

    /// サービスの名前を替えて作る。テスト用。
    pub fn with_service(service: &str) -> Keychain {
        Keychain {
            service: service.to_string(),
        }
    }
}

impl Keychain {
    /// 事業者の項目があるか。項目の属性だけを調べ、API キーそのものは読み出さない。
    pub fn exists(&self, provider: Provider) -> bool {
        use security_framework::item::{ItemClass, ItemSearchOptions};
        ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(&self.service)
            .account(provider.name())
            .load_attributes(true)
            .limit(1)
            .search()
            .map(|found| !found.is_empty())
            .unwrap_or(false)
    }
}

impl Default for Keychain {
    fn default() -> Self {
        Keychain::new()
    }
}

/// キーチェーンが「項目がない」ときに返す番号(errSecItemNotFound)。
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

fn keychain_error(action: &str, error: &security_framework::base::Error) -> KeyStoreError {
    KeyStoreError(format!("{} (code {})", action, error.code()))
}

impl KeyStore for Keychain {
    fn get(&self, provider: Provider) -> Result<Option<ApiKey>, KeyStoreError> {
        match security_framework::passwords::get_generic_password(&self.service, provider.name()) {
            Ok(bytes) => {
                let text = String::from_utf8(bytes).map_err(|_| {
                    KeyStoreError("The keychain item is in an unreadable format".to_string())
                })?;
                ApiKey::parse(&text)
                    .map(Some)
                    .map_err(|message| KeyStoreError(format!("Keychain: {}", message)))
            }
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(keychain_error(
                "Could not read the API key from the keychain",
                &error,
            )),
        }
    }

    fn set(&self, provider: Provider, key: &ApiKey) -> Result<(), KeyStoreError> {
        security_framework::passwords::set_generic_password(
            &self.service,
            provider.name(),
            key.expose().as_bytes(),
        )
        .map_err(|error| keychain_error("Could not store the API key in the keychain", &error))
    }

    fn remove(&self, provider: Provider) -> Result<bool, KeyStoreError> {
        match security_framework::passwords::delete_generic_password(&self.service, provider.name())
        {
            Ok(()) => Ok(true),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(false),
            Err(error) => Err(keychain_error(
                "Could not delete the API key from the keychain",
                &error,
            )),
        }
    }
}

const USAGE: &str = "\
Usage:
  fluo key set <provider>      Enter an API key and store it in the keychain (input is hidden)
  fluo key remove <provider>   Delete the API key from the keychain
  fluo key list                List the providers that have an API key

Providers: groq, openai (speech recognition), anthropic (LLM formatting)
";

/// 端末から、画面に写さずに API キーを受ける。端末でなければ(パイプなど)、
/// 標準入力の最初の 1 行を読む。どちらもコマンドの履歴には残らない。
pub(crate) fn read_secret(provider: Provider) -> io::Result<String> {
    if io::stdin().is_terminal() {
        rpassword::prompt_password(format!("API key for {}: ", provider.name()))
    } else {
        let mut line = String::new();
        io::stdin().lock().read_line(&mut line)?;
        Ok(line)
    }
}

/// `fluo key <引数…>` の中身。置き場所、入力、出力を受け取る(テストで替えるため)。
pub(crate) fn run(
    args: &[String],
    store: &dyn KeyStore,
    read_secret: &mut dyn FnMut(Provider) -> io::Result<String>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["list"] => {
            let mut code = 0;
            for provider in Provider::ALL {
                match store.get(provider) {
                    Ok(Some(_)) => {
                        let _ = writeln!(out, "{}", provider.name());
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let _ = writeln!(err, "fluo key: {}: {}", provider.name(), error.0);
                        code = 1;
                    }
                }
            }
            code
        }
        ["set", name] => {
            let Some(provider) = parse_provider(name, err) else {
                return 2;
            };
            let input = match read_secret(provider) {
                Ok(input) => input,
                Err(_) => {
                    let _ = writeln!(err, "fluo key: could not read the API key input");
                    return 1;
                }
            };
            let key = match ApiKey::parse(&input) {
                Ok(key) => key,
                Err(message) => {
                    let _ = writeln!(err, "fluo key: {}", message);
                    return 1;
                }
            };
            match store.set(provider, &key) {
                Ok(()) => {
                    let _ = writeln!(
                        err,
                        "Stored the API key for {} in the keychain",
                        provider.name()
                    );
                    0
                }
                Err(error) => {
                    let _ = writeln!(err, "fluo key: {}", key.scrub(&error.0));
                    1
                }
            }
        }
        ["set", _, ..] => {
            // 引数に書かれた API キーは、コマンドの履歴に残る。受け付けず、写しもしない。
            let _ = writeln!(
                err,
                "fluo key: do not pass the API key as an argument (it stays in the shell history). \
                 Run fluo key set <provider> and enter it at the prompt"
            );
            2
        }
        ["remove", name] => {
            let Some(provider) = parse_provider(name, err) else {
                return 2;
            };
            match store.remove(provider) {
                Ok(true) => {
                    let _ = writeln!(
                        err,
                        "Deleted the API key for {} from the keychain",
                        provider.name()
                    );
                    0
                }
                Ok(false) => {
                    let _ = writeln!(err, "No API key is set for {}", provider.name());
                    0
                }
                Err(error) => {
                    let _ = writeln!(err, "fluo key: {}", error.0);
                    1
                }
            }
        }
        _ => {
            let _ = write!(err, "{}", USAGE);
            2
        }
    }
}

fn parse_provider(name: &str, err: &mut dyn Write) -> Option<Provider> {
    let provider = Provider::parse(name);
    if provider.is_none() {
        let names: Vec<&str> = Provider::ALL.iter().map(|p| p.name()).collect();
        // 事業者の名前の位置に API キーを書いてしまった場合に備え、入力は写さない。
        let _ = writeln!(
            err,
            "fluo key: unknown provider. Available names: {}",
            quoted(&names)
        );
    }
    provider
}

/// 端末の中だけに置く、代役の置き場所。
#[cfg(test)]
pub(crate) mod memory {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub(crate) struct MemoryStore {
        keys: Mutex<HashMap<Provider, ApiKey>>,
        /// `get` が失敗を返すようにする。
        pub fail: bool,
    }

    impl MemoryStore {
        /// 読むたびに失敗する置き場所。
        pub fn failing() -> MemoryStore {
            MemoryStore {
                fail: true,
                ..MemoryStore::default()
            }
        }

        pub fn with(keys: &[(Provider, &str)]) -> MemoryStore {
            let store = MemoryStore::default();
            for (provider, key) in keys {
                store.set(*provider, &ApiKey::parse(key).unwrap()).unwrap();
            }
            store
        }
    }

    impl KeyStore for MemoryStore {
        fn get(&self, provider: Provider) -> Result<Option<ApiKey>, KeyStoreError> {
            if self.fail {
                return Err(KeyStoreError("代役の失敗".to_string()));
            }
            Ok(self.keys.lock().unwrap().get(&provider).cloned())
        }

        fn set(&self, provider: Provider, key: &ApiKey) -> Result<(), KeyStoreError> {
            self.keys.lock().unwrap().insert(provider, key.clone());
            Ok(())
        }

        fn remove(&self, provider: Provider) -> Result<bool, KeyStoreError> {
            Ok(self.keys.lock().unwrap().remove(&provider).is_some())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::MemoryStore;
    use super::*;

    const SECRET: &str = "sk-test-0123456789abcdefSECRET";

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    /// コマンドを実行し、終了の番号、標準出力、標準エラー出力を返す。
    fn run_with(store: &MemoryStore, args: &[&str], input: Option<&str>) -> (i32, String, String) {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut asked = 0;
        let code = run(
            &strings(args),
            store,
            &mut |_| {
                asked += 1;
                input
                    .map(str::to_string)
                    .ok_or_else(|| io::Error::other("入力なし"))
            },
            &mut out,
            &mut err,
        );
        if input.is_none() {
            assert_eq!(asked, 0, "入力を求めてはならない場面で求めた");
        }
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn api_key_does_not_show_itself() {
        let key = ApiKey::parse(&format!("  {}\n", SECRET)).unwrap();
        assert_eq!(key.expose(), SECRET);
        assert_eq!(format!("{:?}", key), "ApiKey(***)");
        assert_eq!(
            key.scrub(&format!("Incorrect API key provided: {}", SECRET)),
            "Incorrect API key provided: ***"
        );
    }

    #[test]
    fn api_key_rejects_bad_input() {
        assert!(ApiKey::parse("").is_err());
        assert!(ApiKey::parse(" \n").is_err());
        assert!(ApiKey::parse("sk abc").is_err());
        assert!(ApiKey::parse("sk-あ").is_err());
        assert!(ApiKey::parse("sk-a\tb").is_err());
    }

    #[test]
    fn set_list_remove() {
        let store = MemoryStore::default();
        let (code, out, _) = run_with(&store, &["list"], None);
        assert_eq!((code, out.as_str()), (0, ""));

        let (code, out, err) = run_with(&store, &["set", "openai"], Some(&format!("{}\n", SECRET)));
        assert_eq!(code, 0);
        assert!(!out.contains(SECRET) && !err.contains(SECRET));
        assert_eq!(
            store.get(Provider::OpenAi).unwrap().unwrap().expose(),
            SECRET
        );

        let (code, _, _) = run_with(&store, &["set", "anthropic"], Some("sk-ant-other"));
        assert_eq!(code, 0);

        // 名前だけを、決まった順で出す。
        let (code, out, err) = run_with(&store, &["list"], None);
        assert_eq!((code, out.as_str()), (0, "openai\nanthropic\n"));
        assert_eq!(err, "");

        let (code, _, _) = run_with(&store, &["remove", "openai"], None);
        assert_eq!(code, 0);
        assert!(store.get(Provider::OpenAi).unwrap().is_none());
        // もともとないものを消しても失敗にしない。
        let (code, _, _) = run_with(&store, &["remove", "openai"], None);
        assert_eq!(code, 0);
        let (_, out, _) = run_with(&store, &["list"], None);
        assert_eq!(out, "anthropic\n");
    }

    #[test]
    fn set_replaces_an_existing_key() {
        let store = MemoryStore::with(&[(Provider::Groq, "gsk_old")]);
        let (code, _, _) = run_with(&store, &["set", "groq"], Some("gsk_new"));
        assert_eq!(code, 0);
        assert_eq!(
            store.get(Provider::Groq).unwrap().unwrap().expose(),
            "gsk_new"
        );
    }

    #[test]
    fn a_key_written_as_an_argument_is_refused_and_not_echoed() {
        let store = MemoryStore::default();
        let (code, out, err) = run_with(&store, &["set", "groq", SECRET], None);
        assert_eq!(code, 2);
        assert!(!out.contains(SECRET) && !err.contains(SECRET));
        assert!(store.get(Provider::Groq).unwrap().is_none());

        // 事業者の名前の位置に書かれた場合も写さない。
        let (code, out, err) = run_with(&store, &["set", SECRET], None);
        assert_eq!(code, 2);
        assert!(!out.contains(SECRET) && !err.contains(SECRET));
        let (code, out, err) = run_with(&store, &["remove", SECRET], None);
        assert_eq!(code, 2);
        assert!(!out.contains(SECRET) && !err.contains(SECRET));
    }

    #[test]
    fn bad_input_and_bad_arguments() {
        let store = MemoryStore::default();
        let (code, _, _) = run_with(&store, &["set", "groq"], Some("\n"));
        assert_eq!(code, 1);
        assert!(store.get(Provider::Groq).unwrap().is_none());
        let (code, _, err) = run_with(&store, &["set", "deepgram"], None);
        assert_eq!(code, 2);
        assert!(err.contains("\"groq\", \"openai\", \"anthropic\""));
        for args in [
            &[][..],
            &["set"][..],
            &["list", "x"][..],
            &["show", "groq"][..],
        ] {
            let (code, _, err) = run_with(&store, args, None);
            assert_eq!(code, 2);
            assert!(err.contains("Usage"));
        }
    }

    #[test]
    fn list_reports_a_store_failure() {
        let store = MemoryStore::failing();
        let (code, out, _) = run_with(&store, &["list"], None);
        assert_eq!((code, out.as_str()), (1, ""));
    }

    /// 実際のキーチェーンでの往復。利用者のキーチェーンに、テスト用のサービスの名前で
    /// 項目を作って消す。`cargo test -p fluo-cloud -- --ignored keychain` で実行する。
    #[test]
    #[ignore]
    fn keychain_round_trip() {
        let store = Keychain::with_service("fluo-test-round-trip");
        let provider = Provider::Groq;
        let _ = store.remove(provider);
        assert!(store.get(provider).unwrap().is_none());
        store
            .set(provider, &ApiKey::parse("gsk_first").unwrap())
            .unwrap();
        store
            .set(provider, &ApiKey::parse("gsk_second").unwrap())
            .unwrap();
        assert_eq!(store.get(provider).unwrap().unwrap().expose(), "gsk_second");
        assert!(store.get(Provider::OpenAi).unwrap().is_none());
        assert!(store.exists(provider));
        assert!(!store.exists(Provider::OpenAi));
        assert!(store.remove(provider).unwrap());
        assert!(!store.remove(provider).unwrap());
        assert!(store.get(provider).unwrap().is_none());
        assert!(!store.exists(provider));
    }
}
